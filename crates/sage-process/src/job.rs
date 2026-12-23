//! A Windows Job Object that contains a whole process tree: kill-on-close,
//! an active-process limit, no breakaway, and job accounting as the only
//! membership authority.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Wdk::Storage::FileSystem::{
    FileProcessIdsUsingFileInformation, NtQueryInformationFile,
};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};

use crate::error::LaunchError;
use crate::handle::NativeHandle;

const MAX_LISTED_PROCESSES: usize = 64;

#[repr(C)]
struct JobProcessIds {
    assigned: u32,
    listed: u32,
    ids: [usize; MAX_LISTED_PROCESSES],
}

#[repr(C)]
struct FileProcessIds {
    listed: u32,
    ids: [usize; MAX_LISTED_PROCESSES],
}

pub struct JobBoundary(NativeHandle);

impl JobBoundary {
    pub fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    pub fn create(active_limit: u32) -> Result<Self, LaunchError> {
        // SAFETY: null security/name creates an unnamed non-inheritable Job,
        // whose new handle is owned by nothing else.
        let job = unsafe { NativeHandle::new(CreateJobObjectW(null(), null())) }
            .map_err(|_| LaunchError::ContainmentFailure)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = active_limit;
        // SAFETY: the information class and structure layout match exactly.
        if unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .map_err(|_| LaunchError::ContainmentFailure)?,
            )
        } == 0
        {
            return Err(LaunchError::ContainmentFailure);
        }
        verify_job(job.raw(), active_limit)?;
        Ok(Self(job))
    }

    /// Assigns `process` to the Job, whose close kills it.
    ///
    /// # Safety
    ///
    /// `process` must be a live process handle the caller owns or borrows for
    /// the call, so a stale value can never name an unrelated process.
    pub unsafe fn assign(&self, process: HANDLE) -> Result<(), LaunchError> {
        // SAFETY: the Job is live and the caller guarantees `process` is.
        if unsafe { AssignProcessToJobObject(self.0.raw(), process) } == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(())
    }

    pub fn terminate(&self) -> Result<(), LaunchError> {
        // SAFETY: the Job is live and exclusively controlled by this supervisor.
        if unsafe { TerminateJobObject(self.0.raw(), 1) } == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(())
    }

    /// Job accounting is the membership authority. No PID is reopened, so a
    /// recycled system PID can never make teardown wait on an unrelated process.
    pub fn active_processes(&self, capacity: u32) -> Result<u32, LaunchError> {
        let accounting = self.accounting()?;
        if accounting.ActiveProcesses > capacity {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(accounting.ActiveProcesses)
    }

    pub fn total_processes(&self) -> Result<u32, LaunchError> {
        Ok(self.accounting()?.TotalProcesses)
    }

    pub(crate) fn holds_open(&self, file: HANDLE) -> bool {
        let mut users = FileProcessIds {
            listed: 0,
            ids: [0; MAX_LISTED_PROCESSES],
        };
        let mut members = JobProcessIds {
            assigned: 0,
            listed: 0,
            ids: [0; MAX_LISTED_PROCESSES],
        };
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the caller's file handle is live, `users` is writable for the
        // size passed, and its layout is the one this information class fills.
        let queried = unsafe {
            NtQueryInformationFile(
                file,
                &raw mut status,
                (&raw mut users).cast(),
                size_of::<FileProcessIds>() as u32,
                FileProcessIdsUsingFileInformation,
            )
        };
        // SAFETY: the Job is live, `members` is writable for the size passed,
        // and its layout is the one this information class fills.
        let listed = unsafe {
            QueryInformationJobObject(
                self.0.raw(),
                JobObjectBasicProcessIdList,
                (&raw mut members).cast(),
                size_of::<JobProcessIds>() as u32,
                null_mut(),
            )
        };
        let users = users.ids.iter().take(users.listed as usize);
        let members = members.ids.iter().take(members.listed as usize);
        queried == 0 && listed != 0 && users.into_iter().any(|id| members.clone().any(|m| m == id))
    }

    fn accounting(&self) -> Result<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, LaunchError> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: accounting is writable and the information class matches it.
        if unsafe {
            QueryInformationJobObject(
                self.0.raw(),
                JobObjectBasicAccountingInformation,
                (&raw mut accounting).cast(),
                u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
                    .map_err(|_| LaunchError::ContainmentFailure)?,
                null_mut(),
            )
        } == 0
        {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(accounting)
    }

    /// Teardown-only bounded convergence. No steady-state timer or polling is
    /// created; Job accounting remains the sole membership authority.
    pub fn wait_for_zero(&self, capacity: u32, deadline: Instant) -> Result<(), LaunchError> {
        bounded_zero_wait(
            || self.active_processes(capacity),
            deadline,
            || std::thread::sleep(Duration::from_millis(1)),
        )
    }
}

fn bounded_zero_wait(
    mut active: impl FnMut() -> Result<u32, LaunchError>,
    deadline: Instant,
    mut pause: impl FnMut(),
) -> Result<(), LaunchError> {
    loop {
        if active()? == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(LaunchError::Deadline);
        }
        pause();
    }
}

fn verify_job(job: HANDLE, active_limit: u32) -> Result<(), LaunchError> {
    let mut actual = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: actual is writable and the class matches its layout.
    if unsafe {
        QueryInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw mut actual).cast(),
            u32::try_from(size_of_val(&actual)).map_err(|_| LaunchError::ContainmentFailure)?,
            null_mut(),
        )
    } == 0
    {
        return Err(LaunchError::ContainmentFailure);
    }
    let flags = actual.BasicLimitInformation.LimitFlags;
    let forbidden = JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    if flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE == 0
        || flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS == 0
        || flags & forbidden != 0
        || actual.BasicLimitInformation.ActiveProcessLimit != active_limit
    {
        return Err(LaunchError::ContainmentFailure);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounting_zero_does_not_require_descendant_object_settlement() {
        // Deterministic model of the separately reproduced Windows ordering.
        // This input is a Job counter, not a query of every descendant handle.
        let observations = std::cell::Cell::new(0);
        assert_eq!(
            bounded_zero_wait(
                || {
                    observations.set(observations.get() + 1);
                    Ok(0)
                },
                Instant::now(),
                || panic!("accounting zero must not acquire a sleep-based settlement assumption"),
            ),
            Ok(())
        );
        assert_eq!(observations.get(), 1);
    }

    #[test]
    fn teardown_wait_reaches_exact_zero_and_times_out_nonzero() {
        let mut observations = [2_u32, 1, 0].into_iter();
        assert_eq!(
            bounded_zero_wait(
                || Ok(observations.next().unwrap_or(0)),
                Instant::now() + Duration::from_secs(1),
                || {}
            ),
            Ok(())
        );
        assert_eq!(
            bounded_zero_wait(|| Ok(1), Instant::now(), || {}),
            Err(LaunchError::Deadline)
        );
    }
}
