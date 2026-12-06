use std::{iter, ptr, slice};

use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
            OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
};
use windows_core::PCWSTR;
use zeroize::Zeroizing;

use super::{CopiedText, PendingClear, random_salt, write_and_track};
use crate::passwords::{VaultError, VaultResult, secret::Secret};

const EXCLUSIONS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];
fn io_error(error: windows_core::Error) -> VaultError {
    VaultError::Io(error.into())
}

fn set_data(format: u32, bytes: &[u8]) -> VaultResult<()> {
    // SAFETY: the allocation is written only within its length, and freed
    // here unless the clipboard took ownership of it.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(io_error)?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(VaultError::Io(std::io::Error::last_os_error()));
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _ = GlobalUnlock(memory);
        if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(io_error(error));
        }
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(iter::once(0)).collect()
}

fn write_concealed(text: &[u8]) -> VaultResult<()> {
    for name in EXCLUSIONS {
        let name = wide(name);
        // SAFETY: `wide` returns a NUL-terminated UTF-16 string.
        let format = unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) };
        if format == 0 {
            return Err(VaultError::Io(std::io::Error::last_os_error()));
        }
        set_data(format, &0u32.to_ne_bytes())?;
    }
    set_data(u32::from(CF_UNICODETEXT.0), text)
}

pub fn copy_concealed(owner: HWND, password: Secret, pending: &PendingClear) -> VaultResult<u64> {
    // SAFETY: `owner` is Sage's live main window, on its thread.
    unsafe { OpenClipboard(Some(owner)) }.map_err(io_error)?;
    let result = write_tracked(password, pending);
    // SAFETY: opened above on this thread.
    let _ = unsafe { CloseClipboard() };
    result
}

fn write_tracked(password: Secret, pending: &PendingClear) -> VaultResult<u64> {
    let text = Zeroizing::new(wide(password.expose()));
    let bytes: Zeroizing<Vec<u8>> =
        Zeroizing::new(text.iter().flat_map(|unit| unit.to_ne_bytes()).collect());
    write_and_track(pending, &bytes, random_salt, |bytes| {
        // SAFETY: the clipboard is open on this thread.
        unsafe { EmptyClipboard() }.map_err(io_error)?;
        write_concealed(bytes).inspect_err(|_| {
            // SAFETY: still open; leaves nothing half-marked behind.
            let _ = unsafe { EmptyClipboard() };
        })
    })
}

unsafe fn still_holds(copied: &CopiedText) -> VaultResult<bool> {
    // SAFETY: the caller holds the clipboard open; the handle stays valid
    // until it closes, and is read only within `GlobalSize`.
    unsafe {
        let format = u32::from(CF_UNICODETEXT.0);
        if IsClipboardFormatAvailable(format).is_err() {
            return Ok(false);
        }
        let handle = GetClipboardData(format).map_err(io_error)?;
        let memory = HGLOBAL(handle.0);
        if GlobalSize(memory) < copied.len() {
            return Ok(false);
        }
        let source = GlobalLock(memory).cast::<u8>();
        if source.is_null() {
            return Err(VaultError::Io(std::io::Error::last_os_error()));
        }
        let held = copied.matches(slice::from_raw_parts(source, copied.len()));
        let _ = GlobalUnlock(memory);
        Ok(held)
    }
}

pub fn clear_due(pending: &PendingClear, generation: Option<u64>) -> VaultResult<()> {
    // SAFETY: opened with no owner on this thread; emptying it then leaves
    // the clipboard with no owner, which is all a clear needs.
    unsafe { OpenClipboard(None) }.map_err(io_error)?;
    let result = pending.clear_due(generation, |copied| {
        // SAFETY: the clipboard is open on this thread.
        if unsafe { still_holds(copied) }? {
            // SAFETY: as above.
            unsafe { EmptyClipboard() }.map_err(io_error)?;
        }
        Ok(())
    });
    // SAFETY: opened above on this thread.
    let _ = unsafe { CloseClipboard() };
    result
}
