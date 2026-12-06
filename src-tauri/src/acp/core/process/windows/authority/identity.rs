//! The diagnostic identity of the retained root process.

use std::{fs::File, io::Read};

use sha2::{Digest, Sha256};
use windows_sys::Win32::System::Threading::{GetProcessId, GetProcessTimes};

use super::super::artifact::process_image_path;
use super::TreeControl;
use crate::acp::core::process::ProcessIdentityReceipt;
use sage_process::error::LaunchError;

const MAX_DIAGNOSTIC_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

impl TreeControl {
    pub(crate) fn process_identity_receipt(&self) -> Result<ProcessIdentityReceipt, LaunchError> {
        let process = self.0.process.raw();
        let process_id = unsafe { GetProcessId(process) };
        let mut creation = windows_sys::Win32::Foundation::FILETIME::default();
        let mut exit = windows_sys::Win32::Foundation::FILETIME::default();
        let mut kernel = windows_sys::Win32::Foundation::FILETIME::default();
        let mut user = windows_sys::Win32::Foundation::FILETIME::default();
        // SAFETY: the supervisor retains query access to the live root handle,
        // and all FILETIME outputs are writable for the duration of the call.
        if process_id == 0
            || unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }
                == 0
        {
            return Err(LaunchError::ContainmentFailure);
        }
        let creation_time_filetime_100ns =
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
        if creation_time_filetime_100ns == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        // The retained root is node.exe for a verified npm .cmd launcher.
        // Never reuse the launcher digest here: diagnostics must describe the
        // actual process whose handle is still owned by the supervisor.
        let image = std::fs::canonicalize(process_image_path(process)?)
            .map_err(|_| LaunchError::IdentityMismatch)?;
        let (executable_sha256, executable_bytes) = bounded_image_digest(&image)?;
        Ok(ProcessIdentityReceipt::new(
            self.0.runtime_epoch,
            process_id,
            creation_time_filetime_100ns,
            executable_sha256,
            executable_bytes,
            image,
        ))
    }
}

fn bounded_image_digest(path: &std::path::Path) -> Result<([u8; 32], u64), LaunchError> {
    let mut file = File::open(path).map_err(|_| LaunchError::IdentityMismatch)?;
    let bytes = file
        .metadata()
        .map_err(|_| LaunchError::IdentityMismatch)?
        .len();
    if bytes == 0 || bytes > MAX_DIAGNOSTIC_IMAGE_BYTES {
        return Err(LaunchError::IdentityMismatch);
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut observed = 0_u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| LaunchError::IdentityMismatch)?;
        if read == 0 {
            break;
        }
        observed = observed
            .saturating_add(u64::try_from(read).map_err(|_| LaunchError::IdentityMismatch)?);
        if observed > bytes {
            return Err(LaunchError::IdentityMismatch);
        }
        hasher.update(&buffer[..read]);
    }
    (observed == bytes)
        .then_some((hasher.finalize().into(), bytes))
        .ok_or(LaunchError::IdentityMismatch)
}
