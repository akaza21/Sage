//! The diagnostic identity of the retained root process.

use std::{fs::File, io::Read};

use sha2::{Digest, Sha256};
use windows_sys::Win32::System::Threading::{GetProcessId, GetProcessTimes};

use super::super::artifact::process_image_path;
use super::TreeControl;
use crate::process::ProcessIdentityReceipt;
use sage_process::error::LaunchError;

const MAX_DIAGNOSTIC_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

impl TreeControl {
    pub fn process_identity_receipt(&self) -> Result<ProcessIdentityReceipt, LaunchError> {
        if let Some(cached) = self.0.identity_receipt.get() {
            return Ok(cached.clone());
        }
        let process = self.0.process.raw();
        // SAFETY: the supervisor retains the live root process handle for the call.
        let process_id = unsafe { GetProcessId(process) };
        let mut creation = windows_sys::Win32::Foundation::FILETIME::default();
        let mut exit = windows_sys::Win32::Foundation::FILETIME::default();
        let mut kernel = windows_sys::Win32::Foundation::FILETIME::default();
        let mut user = windows_sys::Win32::Foundation::FILETIME::default();
        if process_id == 0
            // SAFETY: the supervisor retains query access to the live root handle,
            // and all FILETIME outputs are writable for the duration of the call.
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
        let image = std::fs::canonicalize(process_image_path(process)?)
            .map_err(|_| LaunchError::IdentityMismatch)?;
        let (executable_sha256, executable_bytes) = bounded_image_digest(&image)?;
        let receipt = ProcessIdentityReceipt::new(
            self.0.runtime_epoch,
            process_id,
            creation_time_filetime_100ns,
            executable_sha256,
            executable_bytes,
            image,
        );
        let _ = self.0.identity_receipt.set(receipt.clone());
        Ok(receipt)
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

#[cfg(test)]
mod tests {
    use crate::process::{TreeExit, launch_script_for_test};

    #[test]
    fn the_receipt_taken_while_live_is_returned_unchanged_after_the_root_exits() {
        let (mut stdin, _stdout, control) = launch_script_for_test(7, "set /p line=").into_parts();
        let live = control.process_identity_receipt().unwrap();
        assert_eq!(live.runtime_epoch(), 7);
        assert_ne!(live.process_id(), 0);
        assert_ne!(live.creation_time_filetime_100ns(), 0);
        assert!(live.executable_bytes() > 0);
        assert!(
            live.canonical_image_path()
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        );

        stdin.close();
        assert!(matches!(control.wait(), Ok(TreeExit::Exited { .. })));

        assert_eq!(control.process_identity_receipt().unwrap(), live);
        assert_eq!(control.clone().process_identity_receipt().unwrap(), live);
    }
}
