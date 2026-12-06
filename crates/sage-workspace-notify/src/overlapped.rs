use std::{
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use windows_sys::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Threading::WaitForSingleObject,
};

pub const ERROR_NOTIFY_ENUM_DIR: i32 = 1022;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;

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
    cancelled: &AtomicBool,
    mut on_armed: impl FnMut(),
    mut on_completion: impl FnMut(WatchCompletion, &[u8]) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    let event = EventHandle::new()?;
    let handle = directory_handle.as_raw_handle() as HANDLE;
    let subtree = i32::from(watch_subtree);

    while !cancelled.load(Ordering::Acquire) {
        let mut overlapped = RawOverlapped::with_event(event.raw());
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
        on_armed();
        loop {
            let result = unsafe { WaitForSingleObject(event.raw(), 100) };
            if cancelled.load(Ordering::Acquire) {
                unsafe { cancel_io(handle, &overlapped) };
            }
            if result == WAIT_OBJECT_0 || cancelled.load(Ordering::Acquire) {
                break;
            }
            if result != WAIT_TIMEOUT {
                return Err(std::io::Error::last_os_error());
            }
        }
        let mut received = 0_u32;
        let completed = unsafe { get_overlapped_result(handle, &overlapped, &mut received, 1) };
        let last_error = (completed == 0)
            .then(|| std::io::Error::last_os_error().raw_os_error())
            .flatten();
        let keep_watching = on_completion(
            WatchCompletion {
                completed,
                received,
                last_error,
                cancelled: cancelled.load(Ordering::Acquire),
            },
            buffer,
        )?;
        if !keep_watching {
            return Ok(());
        }
    }
    Ok(())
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
