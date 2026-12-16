//! Shared process spawn helpers that serialize Windows child spawns against
//! `pipe_spawn::spawn_with_fd34_pipes` so no concurrent Sage child process can ever inherit
//! Chromium's anonymous fd 3 / fd 4 CDP pipes (`P2-7`).

use std::io;
use std::process::{Child, Command, Output};

/// Spawns a `std::process::Command` serialized against `spawn_with_fd34_pipes` on Windows.
pub fn spawn_std(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    let _guard = crate::pipe_spawn::PIPE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cmd.spawn()
}

/// Runs `cmd.output()` with child creation serialized against `spawn_with_fd34_pipes` on Windows.
pub fn output_std(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = spawn_std(cmd)?;
    child.wait_with_output()
}

/// Spawns a `tokio::process::Command` serialized against `spawn_with_fd34_pipes` on Windows.
pub fn spawn_tokio(cmd: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    #[cfg(windows)]
    let _guard = crate::pipe_spawn::PIPE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cmd.spawn()
}
