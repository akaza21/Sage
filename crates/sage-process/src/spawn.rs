//! Hidden-console child launches. On Windows only one launch runs at a time,
//! because a child inherits every handle that is inheritable at that moment,
//! and each child ends with Sage, even one that was never resumed.
//!
//! Every background child spawned through this module receives `CREATE_NO_WINDOW`
//! on Windows so no console or Windows Terminal window can appear.

use std::io;
use std::process::{Child, Command};

#[cfg(windows)]
pub use windows::Launch;

#[cfg(windows)]
mod windows {
    use std::ffi::c_int;
    use std::io;
    use std::os::windows::{io::RawHandle, process::CommandExt as _};
    use std::process::{Child, Command};
    use std::sync::{LazyLock, Mutex, MutexGuard, Once, PoisonError};

    use windows_sys::Win32::Foundation::HANDLE;

    use crate::job::JobBoundary;

    static LAUNCHING: Mutex<()> = Mutex::new(());
    static ENDS_WITH_SAGE: LazyLock<Option<JobBoundary>> =
        LazyLock::new(|| JobBoundary::create(u32::MAX).ok());

    unsafe extern "C" {
        safe fn atexit(handler: extern "C" fn()) -> c_int;
    }

    extern "C" fn finish_the_running_launch() {
        std::mem::forget(LAUNCHING.lock());
    }

    /// The only launch that runs. Hold it from the first inheritable handle
    /// until the child is in its job; Sage does not exit in between.
    pub struct Launch(#[expect(dead_code, reason = "held for its drop")] MutexGuard<'static, ()>);

    impl Launch {
        pub fn begin() -> Self {
            static AT_EXIT: Once = Once::new();
            AT_EXIT.call_once(|| {
                atexit(finish_the_running_launch);
            });
            Self(LAUNCHING.lock().unwrap_or_else(PoisonError::into_inner))
        }

        /// # Safety
        ///
        /// `process` must be a live process handle.
        pub unsafe fn end_with_sage(&self, process: HANDLE) {
            if let Some(job) = &*ENDS_WITH_SAGE {
                // SAFETY: the caller guarantees that `process` is live.
                let _ = unsafe { job.assign(process) };
            }
        }
    }

    pub(super) fn spawn<C>(
        spawn: impl FnOnce() -> io::Result<C>,
        handle: impl FnOnce(&C) -> Option<RawHandle>,
    ) -> io::Result<C> {
        let launch = Launch::begin();
        let child = spawn()?;
        if let Some(process) = handle(&child) {
            // SAFETY: `child` owns this live handle.
            unsafe { launch.end_with_sage(process as HANDLE) };
        }
        Ok(child)
    }

    pub(super) fn spawn_std(cmd: &mut Command, flags: u32) -> io::Result<Child> {
        use std::os::windows::io::AsRawHandle as _;
        cmd.creation_flags(crate::console::CREATION_FLAGS | flags);
        spawn(|| cmd.spawn(), |child| Some(child.as_raw_handle()))
    }

    pub(super) fn spawn_tokio(
        cmd: &mut tokio::process::Command,
        flags: u32,
    ) -> io::Result<tokio::process::Child> {
        cmd.creation_flags(crate::console::CREATION_FLAGS | flags);
        spawn(|| cmd.spawn(), tokio::process::Child::raw_handle)
    }
}

pub fn spawn_std(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    {
        windows::spawn_std(cmd, 0)
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

pub fn spawn_suspended_std(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    crate::process_group::isolate(cmd);
    #[cfg(windows)]
    {
        windows::spawn_std(cmd, crate::process_tree::CREATION_FLAGS)
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

pub fn spawn_tokio(cmd: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    #[cfg(windows)]
    {
        windows::spawn_tokio(cmd, 0)
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

pub fn spawn_suspended_tokio(
    cmd: &mut tokio::process::Command,
) -> io::Result<tokio::process::Child> {
    #[cfg(unix)]
    crate::process_group::isolate(cmd.as_std_mut());
    #[cfg(windows)]
    {
        windows::spawn_tokio(cmd, crate::process_tree::CREATION_FLAGS)
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}
