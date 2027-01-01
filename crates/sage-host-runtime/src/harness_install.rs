//! Contained 1-click curated harness CLI installer driven strictly by static
//! `KNOWN_HARNESS_SPECS` lookup (never accepts arbitrary command strings).

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_acp_core::{
    bounded_redacted_output, find_local_executable_in_path, inherited_environment,
    known_harness_spec,
};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_host_protocol::event::{HostEvent, WireHarnessInstallProgress, WireHarnessInstallState};
use sage_host_protocol::rpc::WireHarnessInstallStatus;
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_std;
use uuid::Uuid;

use crate::engine_state_types::RunningInstall;
use crate::local_engine::LocalHostEngine;

const INSTALL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(250);
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const PROGRESS_TAIL_BYTES: usize = 4 * 1024;
const MAX_ERROR_BYTES: usize = 300;

/// Static curated installation command resolved strictly by `harness_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuratedInstallPlan {
    pub harness_id: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
}

#[cfg(windows)]
const NPM_BIN: &str = "npm.cmd";
#[cfg(not(windows))]
const NPM_BIN: &str = "npm";
#[cfg(windows)]
const SHELL_BIN: &str = "powershell.exe";
#[cfg(not(windows))]
const SHELL_BIN: &str = "/bin/sh";
#[cfg(windows)]
const CLAUDE_ARGS: &[&str] = &[
    "-NoProfile",
    "-Command",
    "irm https://claude.ai/install.ps1 | iex",
];
#[cfg(not(windows))]
const CLAUDE_ARGS: &[&str] = &["-c", "curl -fsSL https://claude.ai/install.sh | bash"];
#[cfg(windows)]
const AGY_ARGS: &[&str] = &[
    "-NoProfile",
    "-Command",
    "irm https://antigravity.google/cli/install.ps1 | iex",
];
#[cfg(not(windows))]
const AGY_ARGS: &[&str] = &[
    "-c",
    "curl -fsSL https://antigravity.google/cli/install.sh | bash",
];

/// Resolves a curated harness ID to its fixed, static installation invocation.
/// Rejects unknown IDs and `ObservationOnly` / unsupported harnesses without spawning.
pub fn curated_install_plan(harness_id: &str) -> Option<CuratedInstallPlan> {
    let spec = known_harness_spec(harness_id)?;
    if spec.binding_id.is_none() || spec.install_command.is_none() {
        return None;
    }
    let (program, args): (&'static str, &'static [&'static str]) = match spec.id {
        "codex" => (NPM_BIN, &["install", "-g", "@openai/codex"]),
        "pi" => (
            NPM_BIN,
            &["install", "-g", "@earendil-works/pi-coding-agent"],
        ),
        "opencode" => (NPM_BIN, &["install", "-g", "opencode-ai"]),
        "claude-code" => (SHELL_BIN, CLAUDE_ARGS),
        "antigravity" => (SHELL_BIN, AGY_ARGS),
        _ => return None,
    };
    Some(CuratedInstallPlan {
        harness_id: spec.id,
        program,
        args,
    })
}

fn install_snapshot(
    install: &RunningInstall,
    state: WireHarnessInstallState,
    error: Option<String>,
) -> WireHarnessInstallStatus {
    WireHarnessInstallProgress {
        install_id: install.install_id.clone(),
        harness_id: install.harness_id.clone(),
        state,
        output_tail: redacted_tail(&install.output),
        error,
    }
}

impl LocalHostEngine {
    pub fn install_harness(&self, harness_id: &str) -> AppResult<WireHarnessInstallStatus> {
        let plan = curated_install_plan(harness_id).ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "Harness '{harness_id}' does not support one-click installation."
            ))
        })?;
        if let Some(existing) = lock(&self.inner.harness_installs.active)
            .get(plan.harness_id)
            .cloned()
        {
            return Ok(install_snapshot(
                &existing,
                WireHarnessInstallState::Running,
                None,
            ));
        }

        let program = resolve_installer_program(plan.program);
        let mut command = Command::new(&program);
        command
            .args(plan.args)
            .env_clear()
            .envs(inherited_environment())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = spawn_suspended_std(&mut command).map_err(|err| {
            let msg = if err.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "Could not find `{}` on PATH. Install the required runtime or use Locate binary.",
                    plan.program
                )
            } else {
                format!("Could not start installer for '{}': {err}", plan.harness_id)
            };
            AppError::InvalidRequest(msg)
        })?;
        let tree = ProcessTree::contain_blocking(&child).map_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            AppError::InvalidRequest(format!(
                "Could not contain installer process for '{}'.",
                plan.harness_id
            ))
        })?;

        let output = Arc::<Mutex<Vec<u8>>>::default();
        let readers = [
            child
                .stdout
                .take()
                .map(|r| spawn_bounded_reader(r, Arc::clone(&output))),
            child
                .stderr
                .take()
                .map(|r| spawn_bounded_reader(r, Arc::clone(&output))),
        ];
        let install = Arc::new(RunningInstall {
            install_id: Uuid::new_v4().to_string(),
            harness_id: plan.harness_id.to_owned(),
            cancelled: AtomicBool::new(false),
            output,
            tree,
        });
        lock(&self.inner.harness_installs.active)
            .insert(install.harness_id.clone(), Arc::clone(&install));
        let initial = install_snapshot(&install, WireHarnessInstallState::Running, None);
        self.emit(HostEvent::HarnessInstallProgress(initial.clone()));

        let engine = self.clone();
        let tracked = Arc::clone(&install);
        let spawned = std::thread::Builder::new()
            .name(format!("sage-install-{}", plan.harness_id))
            .spawn(move || supervise_install(engine, tracked, child, readers));
        if spawned.is_err() {
            install.abort();
            self.inner
                .harness_installs
                .remove_if_current(&install.harness_id, &install.install_id);
            return Err(AppError::InvalidRequest(format!(
                "Could not supervise installer for '{}'.",
                plan.harness_id
            )));
        }
        Ok(initial)
    }

    pub fn cancel_harness_install(&self, install_id: &str) {
        self.inner.harness_installs.cancel(install_id);
    }
}

fn supervise_install(
    engine: LocalHostEngine,
    install: Arc<RunningInstall>,
    mut child: Child,
    readers: [Option<std::thread::JoinHandle<()>>; 2],
) {
    let started = Instant::now();
    let mut last_emit = Instant::now();
    let mut last_len = 0usize;

    let (final_state, final_error, normal_exit) = loop {
        if install.cancelled.load(Ordering::Acquire) {
            reap_aborted_child(&install, &mut child);
            break (WireHarnessInstallState::Cancelled, None, false);
        }
        if started.elapsed() >= INSTALL_TIMEOUT {
            reap_aborted_child(&install, &mut child);
            break (
                WireHarnessInstallState::Failed,
                Some("Installation timed out after 5 minutes.".to_owned()),
                false,
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                install.tree.mark_root_reaped();
                if install.cancelled.load(Ordering::Acquire) {
                    break (WireHarnessInstallState::Cancelled, None, false);
                }
                if status.success() {
                    break (WireHarnessInstallState::Completed, None, true);
                }
                let code = status.code().map_or_else(
                    || "terminated by signal".to_owned(),
                    |c| format!("exit code {c}"),
                );
                break (
                    WireHarnessInstallState::Failed,
                    Some(format_failure_error(&install.output, &code)),
                    true,
                );
            }
            Ok(None) => {
                let current_len = lock(&install.output).len();
                if current_len != last_len && last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    last_len = current_len;
                    last_emit = Instant::now();
                    engine.emit(HostEvent::HarnessInstallProgress(install_snapshot(
                        &install,
                        WireHarnessInstallState::Running,
                        None,
                    )));
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(err) => {
                reap_aborted_child(&install, &mut child);
                break (
                    WireHarnessInstallState::Failed,
                    Some(format!("Installer wait error: {err}")),
                    false,
                );
            }
        }
    };

    if normal_exit {
        for handle in readers.into_iter().flatten() {
            let _ = handle.join();
        }
    }
    engine
        .inner
        .harness_installs
        .remove_if_current(&install.harness_id, &install.install_id);
    if final_state == WireHarnessInstallState::Completed {
        engine.inner.harness_version_cache.clear();
        engine.rediscover_harnesses_blocking();
    }
    engine.emit(HostEvent::HarnessInstallProgress(install_snapshot(
        &install,
        final_state,
        final_error,
    )));
}

fn reap_aborted_child(install: &RunningInstall, child: &mut Child) {
    install.tree.terminate();
    let _ = child.kill();
    let _ = child.wait();
    install.tree.mark_root_reaped();
}

fn resolve_installer_program(program: &str) -> PathBuf {
    if program.contains(['/', '\\']) {
        return PathBuf::from(program);
    }
    if let Some(found) = find_local_executable_in_path(program, std::env::var_os("PATH").as_deref())
    {
        return found;
    }
    #[cfg(unix)]
    if program == "npm" {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let nvm = home
            .as_deref()
            .map(sage_acp_core::discover_nvm_node_bins)
            .unwrap_or_default();
        if let Some(found) = sage_acp_core::unix_node_candidate_roots(home.as_deref(), &nvm)
            .into_iter()
            .map(|r| r.join("npm"))
            .find(|p| p.is_file())
        {
            return found;
        }
    }
    PathBuf::from(program)
}

fn spawn_bounded_reader(
    mut reader: impl Read + Send + 'static,
    sink: Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        while let Ok(read @ 1..) = reader.read(&mut chunk) {
            let mut buf = lock(&sink);
            let room = MAX_OUTPUT_BYTES.saturating_sub(buf.len());
            if room > 0 {
                buf.extend_from_slice(&chunk[..read.min(room)]);
            }
        }
    })
}

fn redacted_tail(sink: &Arc<Mutex<Vec<u8>>>) -> String {
    let raw = String::from_utf8_lossy(&lock(sink)).into_owned();
    let redacted = bounded_redacted_output(&strip_ansi_codes(&raw), MAX_OUTPUT_BYTES);
    slice_tail_utf8(&redacted, PROGRESS_TAIL_BYTES).to_owned()
}

fn format_failure_error(sink: &Arc<Mutex<Vec<u8>>>, fallback: &str) -> String {
    redacted_tail(sink)
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map_or_else(
            || format!("Installer failed ({fallback})."),
            |line| bounded_redacted_output(line, MAX_ERROR_BYTES),
        )
}

fn slice_tail_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len().saturating_sub(max_bytes);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    tail.find('\n').map_or(tail, |idx| &tail[idx + 1..])
}

fn strip_ansi_codes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.find(|end| ('@'..='~').contains(end));
            }
            Some(']') => {
                chars.find(|end| matches!(end, '\u{7}' | '\\'));
            }
            _ => {}
        }
    }
    out
}
