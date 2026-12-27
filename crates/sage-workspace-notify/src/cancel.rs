use std::{
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct ThreadCounter {
    state: Mutex<usize>,
    done: Condvar,
}

impl ThreadCounter {
    pub(crate) fn enter(self: &Arc<Self>) -> ActiveThreadGuard {
        let mut count = sage_core::sync::lock(&self.state);
        *count += 1;
        ActiveThreadGuard {
            counter: Arc::clone(self),
        }
    }

    pub(crate) fn wait_zero(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut count = sage_core::sync::lock(&self.state);
        while *count > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, wait) = self
                .done
                .wait_timeout(count, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            count = next;
            if wait.timed_out() && *count > 0 {
                break;
            }
        }
    }
}

pub(crate) struct ActiveThreadGuard {
    counter: Arc<ThreadCounter>,
}

impl Drop for ActiveThreadGuard {
    fn drop(&mut self) {
        let mut count = sage_core::sync::lock(&self.counter.state);
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.counter.done.notify_all();
        }
    }
}

type CancelWake = dyn Fn() + Send + Sync;

pub struct WatchCancel {
    cancelled: AtomicBool,
    waiters: Mutex<Vec<Weak<CancelWake>>>,
    #[cfg(windows)]
    event: WinCancelEvent,
    #[cfg(target_os = "linux")]
    event_fd: LinuxEventFd,
    #[cfg(target_os = "macos")]
    run_loops: Mutex<Vec<MacRunLoop>>,
}

impl WatchCancel {
    pub fn try_new() -> std::io::Result<Self> {
        Ok(Self {
            cancelled: AtomicBool::new(false),
            waiters: Mutex::new(Vec::new()),
            #[cfg(windows)]
            event: WinCancelEvent::new()?,
            #[cfg(target_os = "linux")]
            event_fd: LinuxEventFd::new()?,
            #[cfg(target_os = "macos")]
            run_loops: Mutex::new(Vec::new()),
        })
    }

    pub fn new() -> Self {
        Self::try_new().expect("create watch cancel signal")
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn register_wake(&self, wake: Weak<CancelWake>) {
        let notify_now = {
            let mut waiters = sage_core::sync::lock(&self.waiters);
            waiters.retain(|w| w.strong_count() > 0);
            waiters.push(wake.clone());
            self.is_cancelled()
        };
        if notify_now && let Some(wake) = wake.upgrade() {
            wake();
        }
    }

    pub fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(windows)]
        self.event.signal();
        #[cfg(target_os = "linux")]
        self.event_fd.signal();
        #[cfg(target_os = "macos")]
        self.stop_run_loops();
        let wakes: Vec<Arc<CancelWake>> = {
            let mut waiters = sage_core::sync::lock(&self.waiters);
            waiters.retain(|w| w.strong_count() > 0);
            waiters.iter().filter_map(Weak::upgrade).collect()
        };
        for wake in wakes {
            wake();
        }
    }

    #[cfg(windows)]
    pub(crate) fn event_raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.event.0
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn event_fd(&self) -> std::os::raw::c_int {
        self.event_fd.0
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn register_run_loop(
        &self,
        rl: *const std::ffi::c_void,
        source: *const std::ffi::c_void,
    ) -> bool {
        let mut loops = sage_core::sync::lock(&self.run_loops);
        if self.is_cancelled() {
            return false;
        }
        // SAFETY: `rl` and `source` are live CoreFoundation objects retained here until unregistered.
        unsafe {
            cf_retain(rl);
            cf_retain(source);
        }
        loops.push(MacRunLoop { rl, source });
        true
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn unregister_run_loop(&self, rl: *const std::ffi::c_void) {
        let mut loops = sage_core::sync::lock(&self.run_loops);
        if let Some(pos) = loops.iter().position(|item| item.rl == rl) {
            let removed = loops.remove(pos);
            drop(removed);
        }
    }

    #[cfg(target_os = "macos")]
    fn stop_run_loops(&self) {
        let loops = sage_core::sync::lock(&self.run_loops);
        for item in loops.iter() {
            // SAFETY: `item.rl` and `item.source` are retained while in `run_loops`;
            // signaling the source before `WakeUp` + `Stop` prevents pre-run-loop races.
            unsafe {
                cf_run_loop_source_signal(item.source);
                cf_run_loop_wake_up(item.rl);
                cf_run_loop_stop(item.rl);
            }
        }
    }
}

impl Default for WatchCancel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
struct WinCancelEvent(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: A Win32 manual-reset event HANDLE can be signaled and waited on across threads.
#[cfg(windows)]
unsafe impl Send for WinCancelEvent {}
// SAFETY: A Win32 manual-reset event HANDLE can be signaled and waited on across threads.
#[cfg(windows)]
unsafe impl Sync for WinCancelEvent {}

#[cfg(windows)]
impl WinCancelEvent {
    fn new() -> std::io::Result<Self> {
        // SAFETY: Null security attributes and name create a private manual-reset event.
        let handle = unsafe {
            windows_sys::Win32::System::Threading::CreateEventW(
                std::ptr::null(),
                1,
                0,
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a live Win32 event handle owned until `Drop`.
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(self.0);
        }
    }
}

#[cfg(windows)]
impl Drop for WinCancelEvent {
    fn drop(&mut self) {
        // SAFETY: `self.0` is exclusively owned and closed once on drop.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(target_os = "linux")]
struct LinuxEventFd(std::os::raw::c_int);

#[cfg(target_os = "linux")]
impl LinuxEventFd {
    fn new() -> std::io::Result<Self> {
        // SAFETY: `eventfd` returns a new descriptor or -1 on error.
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(Self(fd))
        }
    }

    fn signal(&self) {
        let value: u64 = 1;
        // SAFETY: `self.0` is a live eventfd and `value` is an 8-byte integer.
        unsafe {
            libc::write(
                self.0,
                (&value as *const u64).cast::<std::ffi::c_void>(),
                std::mem::size_of::<u64>(),
            );
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxEventFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is exclusively owned and closed once on drop.
        unsafe {
            libc::close(self.0);
        }
    }
}

#[cfg(target_os = "macos")]
struct MacRunLoop {
    rl: *const std::ffi::c_void,
    source: *const std::ffi::c_void,
}

// SAFETY: `CFRunLoopRef` and `CFRunLoopSourceRef` are retained on registration and thread-safe to signal/stop.
#[cfg(target_os = "macos")]
unsafe impl Send for MacRunLoop {}
// SAFETY: `CFRunLoopRef` and `CFRunLoopSourceRef` are retained on registration and thread-safe to signal/stop.
#[cfg(target_os = "macos")]
unsafe impl Sync for MacRunLoop {}

#[cfg(target_os = "macos")]
impl Drop for MacRunLoop {
    fn drop(&mut self) {
        // SAFETY: Both `rl` and `source` were retained via `CFRetain` on insertion.
        unsafe {
            cf_release(self.source);
            cf_release(self.rl);
        }
    }
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    #[link_name = "CFRetain"]
    fn cf_retain(cf: *const std::ffi::c_void) -> *const std::ffi::c_void;
    #[link_name = "CFRelease"]
    fn cf_release(cf: *const std::ffi::c_void);
    #[link_name = "CFRunLoopSourceSignal"]
    fn cf_run_loop_source_signal(source: *const std::ffi::c_void);
    #[link_name = "CFRunLoopWakeUp"]
    fn cf_run_loop_wake_up(rl: *const std::ffi::c_void);
    #[link_name = "CFRunLoopStop"]
    fn cf_run_loop_stop(rl: *const std::ffi::c_void);
}
