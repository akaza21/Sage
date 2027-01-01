use crate::types::{ProcessCategory, ResourceAggregate};

pub(crate) const GROUP_COUNT: usize = 4;
const ALL: u8 = 1;
const APP_AND_AGENTS: u8 = 2;
const HARNESSES: u8 = 4;
const WEBVIEW: u8 = 8;

pub fn normalize_cpu_percent(cpu: f64) -> f64 {
    if !cpu.is_finite() || cpu.abs() < 0.005 {
        0.0
    } else {
        cpu
    }
}

pub(crate) fn membership(category: ProcessCategory, harness_group: Option<&str>) -> u8 {
    let mut mask = ALL;
    mask |= if category.is_browser() {
        WEBVIEW
    } else {
        APP_AND_AGENTS
    };
    if category == ProcessCategory::Harness || harness_group.is_some() {
        mask |= HARNESSES;
    }
    mask
}

pub(crate) struct ProcTick {
    pub(crate) mask: u8,
    pub(crate) cpu_percent: f64,
    pub(crate) cpu_delta_ms: f64,
    pub(crate) rss: u64,
    pub(crate) unique_memory: u64,
    pub(crate) read_delta: u64,
    pub(crate) write_delta: u64,
    pub(crate) elapsed_secs: f64,
}

#[derive(Default)]
pub(crate) struct GroupAcc {
    cpu_ms: f64,
    peak_rss: u64,
    peak_memory: u64,
    io_read: u64,
    io_write: u64,
    pub(crate) starts: u64,
    pub(crate) exits: u64,
}

impl GroupAcc {
    pub(crate) fn fold(&mut self, bit: u8, ticks: &[ProcTick]) -> ResourceAggregate {
        let members: Vec<&ProcTick> = ticks.iter().filter(|tick| tick.mask & bit != 0).collect();
        let sum = |value: fn(&ProcTick) -> u64| members.iter().map(|tick| value(tick)).sum::<u64>();
        let (read_delta, write_delta, rss, memory) = (
            sum(|tick| tick.read_delta),
            sum(|tick| tick.write_delta),
            sum(|tick| tick.rss),
            sum(|tick| tick.unique_memory),
        );
        self.cpu_ms += members.iter().map(|tick| tick.cpu_delta_ms).sum::<f64>();
        self.io_read = self.io_read.saturating_add(read_delta);
        self.io_write = self.io_write.saturating_add(write_delta);
        self.peak_rss = self.peak_rss.max(rss);
        self.peak_memory = self.peak_memory.max(memory);
        let secs = members.first().map_or(1.0, |tick| tick.elapsed_secs);
        ResourceAggregate {
            process_count: members.len(),
            current_cpu_percent: normalize_cpu_percent(
                members.iter().map(|tick| tick.cpu_percent).sum(),
            ),
            observed_cpu_time_ms: self.cpu_ms as u64,
            current_rss_bytes: rss,
            peak_rss_bytes: self.peak_rss,
            current_memory_bytes: memory,
            peak_memory_bytes: self.peak_memory,
            io_read_bytes_per_second: read_delta as f64 / secs,
            io_write_bytes_per_second: write_delta as f64 / secs,
            io_read_bytes_total: self.io_read,
            io_write_bytes_total: self.io_write,
            process_starts: self.starts,
            process_exits: self.exits,
        }
    }
}

#[cfg(test)]
mod tests;
