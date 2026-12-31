use std::time::Duration;

#[inline]
pub(super) fn duration_us(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// Returns the calling thread's accumulated CPU time in microseconds, or `None`
/// when the platform or OS cannot report per-thread CPU time.
pub fn current_thread_cpu_us() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid mutable stack `timespec` and `CLOCK_THREAD_CPUTIME_ID` is a
        // standard POSIX clock identifier on Unix platforms.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
            return None;
        }
        let secs = u64::try_from(ts.tv_sec).ok()?;
        let nsecs = u64::try_from(ts.tv_nsec).ok()?;
        Some(secs.saturating_mul(1_000_000).saturating_add(nsecs / 1_000))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        // SAFETY: `GetCurrentThread` returns a valid pseudo-handle and all four `FILETIME`
        // pointers refer to initialized local stack variables.
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return None;
        }
        let to_u64 =
            |ft: FILETIME| (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        let ticks_100ns = to_u64(kernel).saturating_add(to_u64(user));
        Some(ticks_100ns / 10)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}
