//! On Windows `git` on PATH is usually Git for Windows' `cmd\git.exe`, a
//! launcher that starts the real `mingw64\bin\git.exe`, which in turn starts
//! filters, transports and helpers. Terminating only the spawned process
//! leaves all of those running. Every Git child is therefore created
//! suspended, assigned to its own kill-on-close Job Object, and only then
//! resumed, so nothing it starts can escape the job. Killing the tree
//! terminates the job, and an exit is proven only once job accounting shows
//! no active process.
//!
//! Git can also run several children at once (parallel checkout workers,
//! parallel fetches). [`MAX_PARALLEL_JOBS`] is derived from the same capacity,
//! and `parallel_limits` caps any repository that asks for more, so the job's
//! process limit is never what stops Git.

/// Processes a Git tree may run at once. More fail to start.
const MAX_TREE_PROCESSES: u32 = 32;
/// Slots kept for the root, Git for Windows' launcher, and the filters,
/// credential and askpass helpers that run alongside parallel jobs.
const TREE_HEADROOM: u32 = 8;
/// Processes one parallel job may need: a submodule fetch can be Git, its
/// transport and a helper; a checkout worker is one process.
const PROCESSES_PER_JOB: u32 = 3;
pub const MAX_PARALLEL_JOBS: u32 = (MAX_TREE_PROCESSES - TREE_HEADROOM) / PROCESSES_PER_JOB;

const _: () = assert!(TREE_HEADROOM + MAX_PARALLEL_JOBS * PROCESSES_PER_JOB <= MAX_TREE_PROCESSES);

#[cfg(not(windows))]
use std::io;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(windows))]
use tokio::process::Child;

#[cfg(windows)]
pub use windows::{CREATION_FLAGS, ProcessTree};

#[cfg(unix)]
use crate::process_group::ProcessGroup;

#[cfg(unix)]
pub struct ProcessTree {
    group: Option<ProcessGroup>,
    root_reaped: AtomicBool,
}

#[cfg(unix)]
impl ProcessTree {
    pub fn contain(child: &Child) -> io::Result<Self> {
        Ok(Self {
            group: child.id().and_then(|p| ProcessGroup::led_by(p).ok()),
            root_reaped: AtomicBool::new(false),
        })
    }
    /// [`Self::contain`] for a child started with `std::process`.
    pub fn contain_blocking(child: &std::process::Child) -> io::Result<Self> {
        Ok(Self {
            group: ProcessGroup::led_by(child.id()).ok(),
            root_reaped: AtomicBool::new(false),
        })
    }
    /// Disarms group signalling once the root process has been reaped so a
    /// recycled PGID can never be signalled.
    pub fn mark_root_reaped(&self) {
        self.root_reaped.store(true, Ordering::Release);
    }
    pub fn terminate(&self) -> bool {
        if self.root_reaped.load(Ordering::Acquire) {
            return false;
        }
        self.group.as_ref().is_some_and(ProcessGroup::terminate)
    }
    pub async fn end_on_request(&self, grace: std::time::Duration) {
        if let Some(group) = &self.group
            && !self.root_reaped.load(Ordering::Acquire)
        {
            group.end_on_request(grace).await;
        }
    }
    pub fn is_empty(&self) -> bool {
        self.group.as_ref().is_none_or(ProcessGroup::is_empty)
    }
    pub fn close(self) {}
}

#[cfg(windows)]
mod windows {
    use std::{io, os::windows::io::AsRawHandle};

    use tokio::process::Child;
    use windows_sys::Win32::{Foundation::HANDLE, System::Threading::CREATE_SUSPENDED};

    use crate::job::JobBoundary;

    use super::MAX_TREE_PROCESSES;

    /// Added to Git's creation flags so it cannot run before containment.
    pub const CREATION_FLAGS: u32 = CREATE_SUSPENDED;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        /// Resumes every thread of a process; a process created suspended has
        /// exactly its primary thread, which std does not expose.
        fn NtResumeProcess(process: HANDLE) -> i32;
    }

    /// One Job Object handle per Git child, closed when the tree is dropped;
    /// closing it kills anything still running.
    pub struct ProcessTree(JobBoundary);

    impl ProcessTree {
        pub fn contain(child: &Child) -> io::Result<Self> {
            let process = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("the suspended Git process has no handle"))?
                as HANDLE;
            Self::contain_handle(process)
        }

        /// [`Self::contain`] for a child started with `std::process`.
        pub fn contain_blocking(child: &std::process::Child) -> io::Result<Self> {
            Self::contain_handle(child.as_raw_handle() as HANDLE)
        }

        fn contain_handle(process: HANDLE) -> io::Result<Self> {
            let job = JobBoundary::create(MAX_TREE_PROCESSES)
                .map_err(|_| io::Error::other("the Git Job Object could not be created"))?;
            // SAFETY: `process` is the live handle the caller's child owns.
            unsafe { job.assign(process) }
                .map_err(|_| io::Error::other("Git could not be assigned to its Job Object"))?;
            // SAFETY: `process` is the live handle the caller's child owns.
            if unsafe { NtResumeProcess(process) } < 0 {
                let _ = job.terminate();
                return Err(io::Error::other(
                    "the contained Git process could not resume",
                ));
            }
            Ok(Self(job))
        }

        /// No-op on Windows: Job Object handles are kernel-owned and immune to PID reuse.
        pub fn mark_root_reaped(&self) {}

        /// Terminates every process in the tree; true when the job accepted it.
        pub fn terminate(&self) -> bool {
            self.0.terminate().is_ok()
        }

        pub fn has_open(&self, file: &std::fs::File) -> bool {
            self.0.holds_open(file.as_raw_handle() as HANDLE)
        }

        /// Closes the job handle; kill-on-close ends anything still running.
        pub fn close(self) {}

        /// True once Job accounting shows no active process, counting any
        /// console host the tree was given. A failed query proves nothing,
        /// so it counts as not empty.
        pub fn is_empty(&self) -> bool {
            self.0
                .active_processes(MAX_TREE_PROCESSES)
                .is_ok_and(|active| active == 0)
        }
    }
}

pub struct GitChild {
    pub root: tokio::process::Child,
    pub tree: ProcessTree,
}

pub async fn wait_until_empty(tree: &ProcessTree, budget: std::time::Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if tree.is_empty() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}
