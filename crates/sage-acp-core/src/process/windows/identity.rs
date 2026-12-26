//! The diagnostic identity of the retained root process.

use std::fs::File;

use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE},
    System::Threading::{GetProcessId, GetProcessTimes},
};

use super::artifact::process_image_path;
use crate::{payload::sha256_of, process::ProcessIdentityReceipt};
use sage_process::error::LaunchError;

const MAX_DIAGNOSTIC_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

pub(super) fn observe(
    process: HANDLE,
    runtime_epoch: u64,
) -> Result<ProcessIdentityReceipt, LaunchError> {
    // SAFETY: the supervisor retains the live root process handle for the call.
    let process_id = unsafe { GetProcessId(process) };
    let [mut creation, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the supervisor retains query access to the live root handle,
    // and all FILETIME outputs are writable for the duration of the call.
    let timed =
        unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
    let created = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    if process_id == 0 || timed == 0 || created == 0 {
        return Err(LaunchError::ContainmentFailure);
    }
    let image = process_image_path(process)?;
    let digest = || {
        let image = std::fs::canonicalize(image).ok()?;
        let file = File::open(&image).ok()?;
        let bytes = file.metadata().ok()?.len();
        (1..=MAX_DIAGNOSTIC_IMAGE_BYTES)
            .contains(&bytes)
            .then_some(())?;
        Some((sha256_of(file, bytes)?, bytes, image))
    };
    let (executable_sha256, executable_bytes, canonical_image_path) =
        digest().ok_or(LaunchError::IdentityMismatch)?;
    Ok(ProcessIdentityReceipt {
        runtime_epoch,
        process_id,
        creation_time_filetime_100ns: created,
        executable_sha256,
        executable_bytes,
        canonical_image_path,
    })
}
