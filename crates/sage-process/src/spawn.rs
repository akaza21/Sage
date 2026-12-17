//! Shared hidden-console child spawn helpers serialized against
//! `pipe_spawn::spawn_with_fd34_pipes` on Windows (`P2-7`, `W56`).
//!
//! Every background child spawned through this module receives `CREATE_NO_WINDOW`
//! on Windows so no console or Windows Terminal window can appear.

use std::io;
use std::process::{Child, Command};

#[cfg(windows)]
fn windows_flags(suspended: bool) -> u32 {
    if suspended {
        crate::console::CREATION_FLAGS | crate::process_tree::CREATION_FLAGS
    } else {
        crate::console::CREATION_FLAGS
    }
}

#[cfg(windows)]
fn with_pipe_lock<R>(f: impl FnOnce() -> R) -> R {
    let _guard = crate::pipe_spawn::PIPE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f()
}

/// Spawns a hidden-console `std::process::Command` serialized against `spawn_with_fd34_pipes`.
pub fn spawn_std(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(windows_flags(false));
        with_pipe_lock(|| cmd.spawn())
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

/// Spawns a hidden-console `std::process::Command` suspended for Job Object containment on Windows
/// (isolated into its own process group on Unix).
pub fn spawn_suspended_std(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    crate::process_group::isolate(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(windows_flags(true));
        with_pipe_lock(|| cmd.spawn())
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

/// Spawns a hidden-console `tokio::process::Command` serialized against `spawn_with_fd34_pipes`.
pub fn spawn_tokio(cmd: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    #[cfg(windows)]
    {
        cmd.creation_flags(windows_flags(false));
        with_pipe_lock(|| cmd.spawn())
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

/// Spawns a hidden-console `tokio::process::Command` suspended for Job Object containment on Windows
/// (isolated into its own process group on Unix).
pub fn spawn_suspended_tokio(
    cmd: &mut tokio::process::Command,
) -> io::Result<tokio::process::Child> {
    #[cfg(unix)]
    crate::process_group::isolate(cmd.as_std_mut());
    #[cfg(windows)]
    {
        cmd.creation_flags(windows_flags(true));
        with_pipe_lock(|| cmd.spawn())
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}
