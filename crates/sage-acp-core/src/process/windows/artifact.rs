use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_TYPE_DISK, GetFileInformationByHandle, GetFileType,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

use super::super::supervisor::{EntryPointKind, LaunchSpec};
use super::MAX_WINDOWS_WIDE;
use crate::payload::{hex, sha256_of};
use sage_process::error::LaunchError;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    volume: u32,
    index: u64,
}

pub(super) struct VerifiedArtifact {
    _held: File,
    pub(super) canonical_path: PathBuf,
    identity: FileIdentity,
}

impl VerifiedArtifact {
    pub(super) fn open(spec: &LaunchSpec) -> Result<Self, LaunchError> {
        Self::open_checked(spec, true)
    }

    /// `hash` reads and hashes the whole file; without it the recorded digest
    /// stands for a file this process already verified and still holds.
    fn open_checked(spec: &LaunchSpec, hash: bool) -> Result<Self, LaunchError> {
        let expected = &spec.artifact;
        let refuse =
            |checkpoint, observed| identity_mismatch(checkpoint, Seen::expected(spec), observed);
        let unread = |checkpoint| move || refuse(checkpoint, Seen::default());
        let canonical_path = std::fs::canonicalize(&expected.canonical_absolute_path)
            .ok()
            .ok_or_else(unread("recorded binding canonical path"))?;
        if !same_windows_path(&canonical_path, &expected.canonical_absolute_path) {
            let observed = Seen::on_disk(&canonical_path);
            return Err(refuse("recorded binding canonical path", observed));
        }
        let share_mode = match expected.entrypoint_kind {
            EntryPointKind::NativeExecutable => FILE_SHARE_READ,
            // cmd.exe opens batch files while allowing a writer to coexist.
            // Revalidate the observed file again while cmd.exe is suspended
            // before allowing it to interpret the launcher.
            EntryPointKind::WindowsBatchLauncher => {
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
            }
        };
        let file = OpenOptions::new()
            .read(true)
            .share_mode(share_mode)
            .open(&canonical_path)
            .ok()
            .ok_or_else(unread("recorded binding open"))?;
        let Some(info) = disk_file_information(&file, FILE_ATTRIBUTE_DIRECTORY) else {
            let observed = Seen::path(canonical_path);
            return Err(refuse("recorded binding file metadata", observed));
        };
        let bytes = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        let seen = |path| Seen {
            bytes: Some(bytes),
            ..Seen::path(path)
        };
        if bytes != expected.byte_len {
            return Err(refuse("recorded binding size", seen(canonical_path)));
        }
        let opened = final_path(&file)
            .ok()
            .and_then(|path| std::fs::canonicalize(path).ok())
            .ok_or_else(unread("recorded binding handle path"))?;
        if !same_windows_path(&opened, &canonical_path) {
            return Err(refuse("recorded binding handle path", seen(opened)));
        }
        if hash {
            let sha256 = sha256_of(&file, bytes).ok_or_else(unread("recorded binding SHA-256"))?;
            if sha256 != expected.sha256 {
                let observed = Seen {
                    sha256: Some(sha256),
                    ..seen(canonical_path)
                };
                return Err(refuse("recorded binding SHA-256", observed));
            }
        }
        Ok(Self {
            _held: file,
            canonical_path,
            identity: FileIdentity {
                volume: info.dwVolumeSerialNumber,
                index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            },
        })
    }

    pub(super) fn matches_running_image(
        &self,
        process: HANDLE,
        spec: &LaunchSpec,
        expected_image: &Path,
    ) -> Result<(), LaunchError> {
        let observed = process_image_path(process)
            .ok()
            .and_then(|image| std::fs::canonicalize(image).ok());
        if !observed
            .as_ref()
            .is_some_and(|observed| same_windows_path(observed, expected_image))
        {
            return Err(identity_mismatch(
                "suspended image",
                Seen::on_disk(expected_image),
                observed.map_or_else(Seen::default, |observed| Seen::on_disk(&observed)),
            ));
        }
        self.revalidate(spec, "suspended .cmd")
    }

    /// A batch launcher cannot be held exclusively because `cmd.exe` must
    /// reopen it. Recheck the observed launcher immediately before spawn and
    /// again while the host is suspended. A native executable is held without
    /// write or delete sharing from its verification on, so it cannot change:
    /// the same file, size and path prove it without hashing a large build
    /// again (that took most of a slow first launch's window).
    pub(super) fn revalidate(
        &self,
        spec: &LaunchSpec,
        checkpoint: &'static str,
    ) -> Result<(), LaunchError> {
        let held = spec.artifact.entrypoint_kind == EntryPointKind::NativeExecutable;
        let current = Self::open_checked(spec, !held)?;
        if current.identity == self.identity {
            return Ok(());
        }
        let checked = |path: &Path| Seen {
            path: Some(path.into()),
            ..Seen::expected(spec)
        };
        Err(identity_mismatch(
            checkpoint,
            checked(&self.canonical_path),
            checked(&current.canonical_path),
        ))
    }
}

pub(in crate::process) fn open_pinned_regular_file(path: &Path) -> Result<File, LaunchError> {
    let canonical = std::fs::canonicalize(path).map_err(|_| LaunchError::Io)?;
    let refuse = |checkpoint, observed| {
        identity_mismatch(checkpoint, Seen::path(path), Seen::path(observed))
    };
    if !same_windows_path(&canonical, path) {
        return Err(refuse("pinned manifest canonical path", &canonical));
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&canonical)
        .map_err(|_| LaunchError::Io)?;
    let refused = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    if disk_file_information(&file, refused).is_none() {
        return Err(refuse("pinned manifest file metadata", &canonical));
    }
    let observed = std::fs::canonicalize(final_path(&file)?).map_err(|_| LaunchError::Io)?;
    if !same_windows_path(&observed, &canonical) {
        return Err(refuse("pinned manifest handle path", &observed));
    }
    Ok(file)
}

fn disk_file_information(
    file: &File,
    refused_attributes: u32,
) -> Option<BY_HANDLE_FILE_INFORMATION> {
    let raw = file.as_raw_handle() as HANDLE;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: raw is borrowed from a live File.
    let disk = unsafe { GetFileType(raw) } == FILE_TYPE_DISK;
    // SAFETY: info is writable and raw remains live for the call.
    (disk
        && unsafe { GetFileInformationByHandle(raw, &mut info) } != 0
        && info.dwFileAttributes & refused_attributes == 0)
        .then_some(info)
}

/// What a check expected or found, for the log.
#[derive(Default)]
struct Seen {
    path: Option<PathBuf>,
    bytes: Option<u64>,
    sha256: Option<[u8; 32]>,
}

impl Seen {
    fn path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
            ..Self::default()
        }
    }

    fn expected(spec: &LaunchSpec) -> Self {
        Self {
            path: Some(spec.artifact.canonical_absolute_path.clone()),
            bytes: Some(spec.artifact.byte_len),
            sha256: Some(spec.artifact.sha256),
        }
    }

    fn on_disk(path: &Path) -> Self {
        let read = || {
            let path = std::fs::canonicalize(path).ok()?;
            let file = File::open(&path).ok()?;
            let bytes = file.metadata().ok()?.len();
            Some(Self {
                path: Some(path),
                bytes: Some(bytes),
                sha256: Some(sha256_of(file, bytes)?),
            })
        };
        read().unwrap_or_default()
    }
}

fn identity_mismatch(checkpoint: &'static str, expected: Seen, observed: Seen) -> LaunchError {
    tracing::warn!(
        checkpoint,
        expected_path = ?expected.path,
        expected_bytes = ?expected.bytes,
        expected_sha256 = ?expected.sha256.map(|digest| hex(&digest)),
        observed_path = ?observed.path,
        observed_bytes = ?observed.bytes,
        observed_sha256 = ?observed.sha256.map(|digest| hex(&digest)),
        "ACP launch identity mismatch"
    );
    LaunchError::IdentityMismatch
}

fn same_windows_path(left: &Path, right: &Path) -> bool {
    comparable_path(left) == comparable_path(right)
}

/// Win32 APIs may return an extended-length (`\\?\`) spelling for the same
/// file that discovery recorded as an ordinary DOS path. Remove only that
/// representation prefix; the complete remaining path still compares exactly
/// (case-insensitively, matching the Windows filesystem).
fn comparable_path(path: &Path) -> Vec<u16> {
    let mut path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|unit| u8::try_from(unit).map_or(unit, |byte| byte.to_ascii_lowercase().into()))
        .collect();
    let verbatim_unc: Vec<u16> = r"\\?\unc\".encode_utf16().collect();
    if path.starts_with(&verbatim_unc) {
        path.drain(2..8);
    } else if path.starts_with(&verbatim_unc[..4]) {
        path.drain(..4);
    }
    path
}

fn final_path(file: &File) -> Result<PathBuf, LaunchError> {
    let handle = file.as_raw_handle() as HANDLE;
    wide_path(|buffer, capacity| {
        // SAFETY: buffer is writable for its capacity and handle is a live disk file.
        unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buffer,
                capacity,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        }
    })
}

pub(super) fn process_image_path(process: HANDLE) -> Result<PathBuf, LaunchError> {
    wide_path(|buffer, capacity| {
        let mut length = capacity;
        // SAFETY: process has query access and buffer/length are writable.
        match unsafe { QueryFullProcessImageNameW(process, 0, buffer, &mut length) } {
            0 => 0,
            _ => length,
        }
    })
}

fn wide_path(fill: impl FnOnce(*mut u16, u32) -> u32) -> Result<PathBuf, LaunchError> {
    let mut buffer = vec![0_u16; MAX_WINDOWS_WIDE];
    match fill(buffer.as_mut_ptr(), MAX_WINDOWS_WIDE as u32) as usize {
        length @ 1..MAX_WINDOWS_WIDE => Ok(OsString::from_wide(&buffer[..length]).into()),
        _ => Err(LaunchError::IdentityMismatch),
    }
}

#[cfg(test)]
#[path = "artifact_held_tests.rs"]
mod held_tests;
