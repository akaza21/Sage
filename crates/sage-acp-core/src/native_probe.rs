//! Plumbing shared by the passive, pre-session model probes: one disposable
//! CLI run from the profile folder over line-delimited stdio.
use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Instant,
};

use serde_json::Value;

use crate::process::graceful_exit;

/// Startup output before the replies is small; this bounds a misbehaving CLI.
const PROBE_BYTES: u64 = 4 * 1024 * 1024;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn cache_entry<T>(
    cache: &Mutex<Vec<([u8; 32], T)>>,
    capacity: usize,
    digest: [u8; 32],
    entry: T,
) {
    if capacity == 0 {
        return;
    }
    let mut cache = lock(cache);
    if let Some((_, existing)) = cache.iter_mut().find(|(key, _)| *key == digest) {
        *existing = entry;
        return;
    }
    if cache.len() >= capacity {
        cache.remove(0);
    }
    cache.push((digest, entry));
}

pub fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    environment
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute() && path.is_dir())
}

/// One line-delimited probe exchange.
pub struct LineProbe<'a, A> {
    pub environment: &'a [(OsString, OsString)],
    pub requests: &'a [Value],
    /// Replies buffered for `collect`; later ones are dropped.
    pub capacity: usize,
    /// Recognizes a reply line; every other line is read past and ignored.
    pub answer: fn(&str) -> Option<A>,
}

/// Runs `command` from the profile folder with only `environment`, writes each
/// request as one line, and lets `collect` read the matched replies. `None`
/// when the CLI could not be started.
///
/// Never a bare kill: closing stdin ends the CLI's line input, and
/// `graceful_exit` leaves it the grace to save a refreshed sign-in.
pub fn exchange_lines<A: Send + 'static, R>(
    mut command: Command,
    probe: LineProbe<'_, A>,
    collect: impl FnOnce(&mpsc::Receiver<A>) -> Option<R>,
) -> Option<Option<R>> {
    command
        .env_clear()
        .envs(probe.environment.iter().cloned())
        .current_dir(profile_directory(probe.environment)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(sage_process::console::CREATION_FLAGS);
    }
    let mut child = sage_process::spawn::spawn_std(&mut command).ok()?;
    let stdout = child.stdout.take();
    let mut stdin = child.stdin.take();
    let (sender, receiver) = mpsc::sync_channel(probe.capacity);
    let answer = probe.answer;
    if let Some(stdout) = stdout {
        thread::spawn(move || {
            let lines = BufReader::new(stdout.take(PROBE_BYTES)).lines();
            // Reads on past the answers (within the bound) so a CLI still
            // finishing after them never blocks on a full or closed pipe.
            for reply in lines.map_while(Result::ok).filter_map(|line| answer(&line)) {
                let _ = sender.try_send(reply);
            }
        });
    }
    let written = stdin.as_mut().is_some_and(|stdin| {
        probe
            .requests
            .iter()
            .try_for_each(|request| writeln!(stdin, "{request}"))
            .and_then(|()| stdin.flush())
            .is_ok()
    });
    let result = written.then(|| collect(&receiver)).flatten();
    thread::spawn(move || {
        let mut child = child;
        drop(stdin);
        graceful_exit::exit_or_kill(&mut child, Instant::now() + graceful_exit::EXIT_GRACE)
    });
    Some(result)
}
