use std::{
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

use windows_sys::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Threading::{INFINITE, WaitForMultipleObjects},
};

use super::cancel::WatchCancel;

pub const ERROR_NOTIFY_ENUM_DIR: i32 = 1022;
const WAIT_OBJECT_0: u32 = 0;

#[derive(Debug, Clone, Copy)]
pub struct WatchCompletion {
    pub completed: i32,
    pub received: u32,
    pub last_error: Option<i32>,
    pub cancelled: bool,
}

pub fn open_notify_directory(directory: &Path) -> std::io::Result<std::fs::File> {
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)
        .open(directory)
}

pub fn overflow_watch_completion(completed: i32, received: u32, last_error: Option<i32>) -> bool {
    if completed != 0 {
        return received == 0;
    }
    last_error == Some(ERROR_NOTIFY_ENUM_DIR)
}

pub fn parse_notify_records(buffer: &[u8], received: usize) -> Vec<(String, u32)> {
    let received = received.min(buffer.len());
    let mut offset = 0_usize;
    let mut records = Vec::new();
    while offset.checked_add(12).is_some_and(|end| end <= received) {
        let Some(next) = buffer
            .get(offset..offset + 4)
            .and_then(|bytes| bytes.try_into().ok())
        else {
            return records;
        };
        let Some(action) = buffer
            .get(offset + 4..offset + 8)
            .and_then(|bytes| bytes.try_into().ok())
        else {
            return records;
        };
        let Some(name_len) = buffer
            .get(offset + 8..offset + 12)
            .and_then(|bytes| bytes.try_into().ok())
            .and_then(|bytes| usize::try_from(u32::from_le_bytes(bytes)).ok())
        else {
            return records;
        };
        let Some(name_end) = offset
            .checked_add(12)
            .and_then(|start| start.checked_add(name_len))
        else {
            return records;
        };
        if name_len % 2 != 0 || name_end > received {
            return records;
        }
        let name = (offset + 12..name_end)
            .step_by(2)
            .map(|index| u16::from_le_bytes([buffer[index], buffer[index + 1]]))
            .collect::<Vec<_>>();
        records.push((String::from_utf16_lossy(&name), u32::from_le_bytes(action)));
        let next = u32::from_le_bytes(next);
        if next == 0 {
            return records;
        }
        let Ok(next) = usize::try_from(next) else {
            return records;
        };
        if next < 12
            || offset
                .checked_add(next)
                .is_none_or(|value| value >= received)
        {
            return records;
        }
        offset += next;
    }
    records
}

pub fn watch_directory_changes(
    directory_handle: std::fs::File,
    buffer: &mut [u8],
    watch_subtree: bool,
    notify_filter: u32,
    cancel: &WatchCancel,
    on_armed: impl FnMut(),
    on_completion: impl FnMut(WatchCompletion, &[u8]) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    watch_directory_changes_ref(
        &directory_handle,
        buffer,
        watch_subtree,
        notify_filter,
        cancel,
        on_armed,
        on_completion,
    )
}

pub(crate) fn watch_directory_changes_ref(
    directory_handle: &std::fs::File,
    buffer: &mut [u8],
    watch_subtree: bool,
    notify_filter: u32,
    cancel: &WatchCancel,
    mut on_armed: impl FnMut(),
    mut on_completion: impl FnMut(WatchCompletion, &[u8]) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    assert!(
        !buffer.is_empty() && buffer.as_ptr().align_offset(4) == 0,
        "watch buffer must be non-empty and DWORD-aligned"
    );
    let event = EventHandle::new()?;
    let handle = directory_handle.as_raw_handle() as HANDLE;
    let subtree = i32::from(watch_subtree);
    let handles = [event.raw(), cancel.event_raw()];

    while !cancel.is_cancelled() {
        let mut overlapped = RawOverlapped::with_event(event.raw());
        // SAFETY: `handle` is an open directory handle with FILE_FLAG_OVERLAPPED,
        // `buffer` is non-empty and DWORD-aligned, and `overlapped` plus `buffer`
        // remain pinned on this frame until `InFlightWatchGuard` completes or drains.
        let requested = unsafe {
            read_directory_changes(
                handle,
                buffer.as_mut_ptr().cast(),
                u32::try_from(buffer.len()).expect("watch buffer fits in u32"),
                subtree,
                notify_filter,
                std::ptr::null_mut(),
                &mut overlapped,
                std::ptr::null(),
            )
        };
        if requested == 0 && std::io::Error::last_os_error().raw_os_error() != Some(997) {
            return Err(std::io::Error::last_os_error());
        }
        let mut guard = InFlightWatchGuard::new(handle, &overlapped);
        on_armed();
        // SAFETY: Both `event.raw()` and `cancel.event_raw()` are live Win32 event handles.
        let wait_result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        let is_cancelled = cancel.is_cancelled();
        if is_cancelled || wait_result == WAIT_OBJECT_0 + 1 {
            // SAFETY: `handle` and `overlapped` belong to the active in-flight request.
            unsafe { cancel_io(handle, &overlapped) };
        } else if wait_result != WAIT_OBJECT_0 {
            let error = std::io::Error::last_os_error();
            drop(guard);
            return Err(error);
        }
        let mut received = 0_u32;
        // SAFETY: `handle` and `overlapped` are live and either signalled or cancelled;
        // `bWait = 1` blocks until the kernel relinquishes both `overlapped` and `buffer`.
        let completed = unsafe { get_overlapped_result(handle, &overlapped, &mut received, 1) };
        guard.disarm();
        let last_error = (completed == 0)
            .then(|| std::io::Error::last_os_error().raw_os_error())
            .flatten();
        let keep_watching = on_completion(
            WatchCompletion {
                completed,
                received,
                last_error,
                cancelled: cancel.is_cancelled(),
            },
            buffer,
        )?;
        if !keep_watching {
            return Ok(());
        }
    }
    Ok(())
}

struct InFlightWatchGuard {
    handle: HANDLE,
    overlapped: *const RawOverlapped,
    active: bool,
}

impl InFlightWatchGuard {
    fn new(handle: HANDLE, overlapped: &RawOverlapped) -> Self {
        Self {
            handle,
            overlapped,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for InFlightWatchGuard {
    fn drop(&mut self) {
        if self.active {
            let mut received = 0_u32;
            // SAFETY: The in-flight overlapped request has not yet been drained; cancel
            // and synchronously wait so the kernel releases `overlapped` and `buffer`
            // before this stack frame unwinds.
            unsafe {
                cancel_io(self.handle, self.overlapped);
                get_overlapped_result(self.handle, self.overlapped, &mut received, 1);
            }
        }
    }
}

#[repr(C)]
struct RawOverlapped {
    internal: usize,
    internal_high: usize,
    offset: [u32; 2],
    event: HANDLE,
}

impl RawOverlapped {
    fn with_event(event: HANDLE) -> Self {
        Self {
            internal: 0,
            internal_high: 0,
            offset: [0, 0],
            event,
        }
    }
}

struct EventHandle(HANDLE);

impl EventHandle {
    fn new() -> std::io::Result<Self> {
        // SAFETY: Passing null security attributes and name creates a valid auto-reset event.
        let handle = unsafe {
            windows_sys::Win32::System::Threading::CreateEventW(
                std::ptr::null(),
                0,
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

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an exclusively owned valid Win32 event handle closed once on drop.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "ReadDirectoryChangesW"]
    fn read_directory_changes(
        directory: HANDLE,
        buffer: *mut std::ffi::c_void,
        buffer_len: u32,
        watch_subtree: i32,
        notify_filter: u32,
        bytes_returned: *mut u32,
        overlapped: *mut RawOverlapped,
        completion_routine: *const std::ffi::c_void,
    ) -> i32;
    #[link_name = "GetOverlappedResult"]
    fn get_overlapped_result(
        handle: HANDLE,
        overlapped: *const RawOverlapped,
        bytes_transferred: *mut u32,
        wait: i32,
    ) -> i32;
    #[link_name = "CancelIoEx"]
    fn cancel_io(handle: HANDLE, overlapped: *const RawOverlapped) -> i32;
}
