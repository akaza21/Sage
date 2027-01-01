use crate::classify::{classify_browser_role, classify_process};
use crate::groups::{GROUP_COUNT, GroupAcc, ProcTick, membership};
use crate::history::{History, HistoryProcess, HistorySample, unix_ms};
use crate::platform_mem::{platform_memory_accounting, read_pid_unique_memory_bytes};
use crate::types::{
    IoSemantics, MemoryAccountingKind, ProcessCategory, ResourceHistoryResponse,
    ResourceProcessSample, ResourceSnapshot,
};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub(crate) const MAX_REPORTED_PROCESSES: usize = 128;
const MAX_ELAPSED_MS: u64 = 30_000;
const COLD_AFTER: Duration = Duration::from_secs(30);
const PRIME_DELAY: Duration = Duration::from_millis(120);
const MAX_COMMAND_CHARS: usize = 240;
const MAX_CLASSIFY_COMMAND_CHARS: usize = 4096;
const HISTORY_PROCESSES: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawProcessInfo {
    pub(crate) pid: u32,
    pub(crate) parent_pid: Option<u32>,
    pub(crate) start_time_secs: u64,
    pub(crate) name: String,
    pub(crate) cpu_percent: f64,
    pub(crate) rss_bytes: u64,
    pub(crate) read_total: u64,
    pub(crate) write_total: u64,
}

pub(crate) fn select_tracked_tree(
    root_pid: u32,
    raw: &[RawProcessInfo],
) -> Vec<(RawProcessInfo, u16)> {
    let mut children: HashMap<u32, Vec<&RawProcessInfo>> = HashMap::new();
    for process in raw {
        if let Some(parent) = process.parent_pid {
            children.entry(parent).or_default().push(process);
        }
    }
    children
        .values_mut()
        .for_each(|kids| kids.sort_by_key(|kid| kid.pid));
    let mut stack: Vec<(&RawProcessInfo, u16)> = raw
        .iter()
        .find(|p| p.pid == root_pid)
        .map(|root| (root, 0))
        .into_iter()
        .collect();
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    while let Some((process, depth)) = stack.pop() {
        if out.len() >= MAX_REPORTED_PROCESSES {
            break;
        }
        if !seen.insert(process.pid) {
            continue;
        }
        out.push((process.clone(), depth));
        let kids = children.get(&process.pid).into_iter().flatten().rev();
        stack.extend(
            kids.filter(|kid| kid.start_time_secs >= process.start_time_secs)
                .map(|kid| (*kid, depth.saturating_add(1))),
        );
    }
    out
}

struct Tracked {
    read_total: u64,
    write_total: u64,
    cpu_ms: f64,
    mask: u8,
}

#[derive(Default)]
struct State {
    active: bool,
    cpu_system: Option<System>,
    last_sampled_at: Option<Instant>,
    tracked: HashMap<String, Tracked>,
    groups: [GroupAcc; GROUP_COUNT],
    history: History,
}

#[derive(Default)]
pub struct ResourceMonitor {
    state: Mutex<State>,
}

fn cpu_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing().with_cpu().without_tasks()
}

fn detail_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_memory()
        .with_disk_usage()
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .without_tasks()
}

fn join_command_bounded(cmd: &[OsString], max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for (idx, arg) in cmd.iter().enumerate() {
        if chars >= max_chars {
            break;
        }
        if idx > 0 {
            out.push(' ');
            chars += 1;
        }
        for ch in arg.to_string_lossy().chars() {
            if chars >= max_chars {
                break;
            }
            out.push(ch);
            chars += 1;
        }
    }
    out
}

fn truncate_command(command: &str) -> String {
    command.chars().take(MAX_COMMAND_CHARS).collect()
}

fn collect_raw(detail: &System, cpu: &System) -> Vec<RawProcessInfo> {
    detail
        .processes()
        .iter()
        .map(|(pid, process)| RawProcessInfo {
            pid: pid.as_u32(),
            parent_pid: process.parent().map(Pid::as_u32),
            start_time_secs: process.start_time(),
            name: process.name().to_string_lossy().into_owned(),
            cpu_percent: crate::groups::normalize_cpu_percent(
                cpu.process(*pid).map_or(0.0, |p| f64::from(p.cpu_usage())),
            ),
            rss_bytes: process.memory(),
            read_total: process.disk_usage().total_read_bytes,
            write_total: process.disk_usage().total_written_bytes,
        })
        .collect()
}

impl ResourceMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_active(&self, active: bool) {
        let mut state = self.lock();
        state.active = active;
        if !active {
            state.cpu_system = None;
            state.last_sampled_at = None;
            state.tracked.clear();
        }
    }

    pub fn query_history(&self, window_ms: u64) -> ResourceHistoryResponse {
        self.lock().history.query(window_ms)
    }

    pub fn sample(&self) -> ResourceSnapshot {
        self.lock().sample()
    }
}

impl State {
    fn sample(&mut self) -> ResourceSnapshot {
        let cold = self.cpu_system.is_none()
            || self
                .last_sampled_at
                .is_none_or(|at| at.elapsed() > COLD_AFTER);
        let system = self.cpu_system.get_or_insert_with(System::new);
        let (elapsed_ms, started) = if cold {
            system.refresh_processes_specifics(ProcessesToUpdate::All, true, cpu_kind());
            std::thread::sleep(PRIME_DELAY);
            let started = Instant::now();
            system.refresh_processes_specifics(ProcessesToUpdate::All, true, cpu_kind());
            self.tracked.clear();
            self.groups = Default::default();
            (PRIME_DELAY.as_millis() as u64, started)
        } else {
            let started = Instant::now();
            system.refresh_processes_specifics(ProcessesToUpdate::All, true, cpu_kind());
            let since = self
                .last_sampled_at
                .map_or(1, |at| at.elapsed().as_millis() as u64);
            (since.clamp(1, MAX_ELAPSED_MS), started)
        };
        let mut detail = System::new();
        detail.refresh_processes_specifics(ProcessesToUpdate::All, true, detail_kind());
        let raw = collect_raw(&detail, system);
        let tree = select_tracked_tree(std::process::id(), &raw);
        let snapshot = self.build(&detail, &tree, raw.len(), elapsed_ms, cold, started);
        self.last_sampled_at = Some(Instant::now());
        snapshot
    }

    fn build(
        &mut self,
        detail: &System,
        tree: &[(RawProcessInfo, u16)],
        scanned: usize,
        elapsed_ms: u64,
        cold: bool,
        started: Instant,
    ) -> ResourceSnapshot {
        let elapsed_secs = elapsed_ms as f64 / 1000.0;
        let root_pid = std::process::id();
        let accounting = platform_memory_accounting();
        let (mut any_os_unique, mut any_fallback) = (false, false);
        let mut classes: HashMap<u32, (ProcessCategory, Option<String>)> = HashMap::new();
        let (mut processes, mut ticks) = (Vec::new(), Vec::new());
        let mut live = HashSet::new();
        for (raw, depth) in tree {
            let full_command = detail
                .process(Pid::from_u32(raw.pid))
                .map_or_else(String::new, |p| {
                    join_command_bounded(p.cmd(), MAX_CLASSIFY_COMMAND_CHARS)
                });
            let command = truncate_command(&full_command);
            let parent = raw.parent_pid.and_then(|pid| classes.get(&pid));
            let (category, harness_group) = classify_process(
                raw.pid,
                root_pid,
                &raw.name,
                &full_command,
                parent.map(|class| class.0),
                parent.and_then(|class| class.1.as_deref()),
            );
            let browser_role = classify_browser_role(category, &raw.name, &full_command);
            let unique_memory_bytes = match read_pid_unique_memory_bytes(raw.pid) {
                Some(bytes) => {
                    any_os_unique = true;
                    if raw.rss_bytes > 0 && accounting != MemoryAccountingKind::PhysicalFootprint {
                        bytes.min(raw.rss_bytes)
                    } else {
                        bytes
                    }
                }
                None => {
                    any_fallback = true;
                    raw.rss_bytes
                }
            };
            classes.insert(raw.pid, (category, harness_group.clone()));
            let key = format!("{}:{}", raw.pid, raw.start_time_secs * 1000);
            let mask = membership(category, harness_group.as_deref());
            let is_new = !self.tracked.contains_key(&key);
            let entry = self.tracked.entry(key.clone()).or_insert(Tracked {
                read_total: raw.read_total,
                write_total: raw.write_total,
                cpu_ms: 0.0,
                mask,
            });
            let cpu_delta_ms = raw.cpu_percent / 100.0 * elapsed_ms as f64;
            let read_delta = raw.read_total.saturating_sub(entry.read_total);
            let write_delta = raw.write_total.saturating_sub(entry.write_total);
            entry.cpu_ms += cpu_delta_ms;
            (entry.read_total, entry.write_total, entry.mask) =
                (raw.read_total, raw.write_total, mask);
            if is_new && !cold {
                self.groups
                    .iter_mut()
                    .enumerate()
                    .filter(|(i, _)| mask >> i & 1 == 1)
                    .for_each(|(_, group)| group.starts += 1);
            }
            processes.push(ResourceProcessSample {
                cpu_time_ms: entry.cpu_ms as u64,
                identity_key: key.clone(),
                pid: raw.pid,
                parent_pid: raw.parent_pid,
                depth: *depth,
                start_time_ms: raw.start_time_secs * 1000,
                name: raw.name.clone(),
                command,
                category,
                browser_role,
                harness_group,
                cpu_percent: raw.cpu_percent,
                rss_bytes: raw.rss_bytes,
                unique_memory_bytes,
                io_read_bytes_per_second: read_delta as f64 / elapsed_secs,
                io_write_bytes_per_second: write_delta as f64 / elapsed_secs,
                io_read_bytes_total: raw.read_total,
                io_write_bytes_total: raw.write_total,
            });
            ticks.push(ProcTick {
                mask,
                cpu_percent: raw.cpu_percent,
                cpu_delta_ms,
                rss: raw.rss_bytes,
                unique_memory: unique_memory_bytes,
                read_delta,
                write_delta,
                elapsed_secs,
            });
            live.insert(key);
        }
        let gone: Vec<String> = self
            .tracked
            .keys()
            .filter(|k| !live.contains(*k))
            .cloned()
            .collect();
        for key in gone {
            if let Some(entry) = self.tracked.remove(&key) {
                self.groups
                    .iter_mut()
                    .enumerate()
                    .filter(|(i, _)| entry.mask >> i & 1 == 1)
                    .for_each(|(_, group)| group.exits += 1);
            }
        }
        let [all, app, harnesses, webview] = [1u8, 2, 4, 8]
            .into_iter()
            .zip(self.groups.iter_mut())
            .map(|(bit, group)| group.fold(bit, &ticks))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or_else(|_| unreachable!());
        let sampled_at_ms = unix_ms();
        self.record(sampled_at_ms, elapsed_ms, &all, &processes, &ticks);
        let memory_accounting = if !processes.is_empty() && !any_os_unique && any_fallback {
            MemoryAccountingKind::ResidentSetSize
        } else {
            accounting
        };
        ResourceSnapshot {
            sampled_at_ms,
            sampling_interval_ms: elapsed_ms,
            active: self.active,
            io_semantics: if cfg!(windows) {
                IoSemantics::AllIo
            } else {
                IoSemantics::Storage
            },
            memory_accounting,
            collection_duration_micros: started.elapsed().as_micros() as u64,
            scanned_process_count: scanned,
            retained_process_count: processes.len(),
            all,
            app_and_agents: app,
            harnesses,
            webview,
            processes,
        }
    }

    fn record(
        &mut self,
        at_ms: u64,
        interval_ms: u64,
        all: &crate::types::ResourceAggregate,
        processes: &[ResourceProcessSample],
        ticks: &[ProcTick],
    ) {
        let mut ranked: Vec<(&ResourceProcessSample, &ProcTick)> =
            processes.iter().zip(ticks).collect();
        ranked.sort_by(|a, b| b.0.cpu_percent.total_cmp(&a.0.cpu_percent));
        let processes = ranked
            .into_iter()
            .take(HISTORY_PROCESSES)
            .map(|(sample, tick)| HistoryProcess {
                identity_key: sample.identity_key.clone(),
                pid: sample.pid,
                name: sample.name.clone(),
                category: sample.category,
                harness_group: sample.harness_group.clone(),
                cpu_percent: sample.cpu_percent,
                rss_bytes: sample.unique_memory_bytes,
                io_read: tick.read_delta,
                io_write: tick.write_delta,
            })
            .collect();
        self.history.push(HistorySample {
            at_ms,
            interval_ms,
            cpu_percent: all.current_cpu_percent,
            rss_bytes: all.current_memory_bytes,
            io_read: ticks.iter().map(|t| t.read_delta).sum(),
            io_write: ticks.iter().map(|t| t.write_delta).sum(),
            processes,
        });
    }
}

#[cfg(test)]
mod tests;
