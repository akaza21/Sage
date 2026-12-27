//! Per-user `0700` short-path OpenSSH `ControlMaster` socket directory
//! verification and `s-<12hex>` socket path generation.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use sage_host_protocol::route::SshTarget;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::TransportError;

/// Leaves headroom below macOS's 104-byte `sockaddr_un.sun_path` limit (and
/// OpenSSH's temporary atomic-bind suffix) when naming sockets `s-<12hex>`.
pub const MAX_CONTROL_SOCKET_PATH_BYTES: usize = 86;

pub fn make_control_socket_path(
    dir: &Path,
    target: &SshTarget,
    nonce: Uuid,
) -> Result<PathBuf, TransportError> {
    let mut hasher = Sha256::new();
    if let Some(user) = &target.user {
        hasher.update(user.as_bytes());
    }
    hasher.update(b"@");
    hasher.update(target.host.as_bytes());
    if let Some(port) = target.port {
        hasher.update(port.to_be_bytes());
    }
    hasher.update(nonce.as_bytes());
    let digest = hasher.finalize();
    let hex12: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    let path = dir.join(format!("s-{hex12}"));
    if path.as_os_str().len() > MAX_CONTROL_SOCKET_PATH_BYTES {
        return Err(TransportError::Io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "SSH control socket path exceeds safe Unix sun_path limit",
        )));
    }
    Ok(path)
}

pub fn ensure_secure_control_dir(dir: &Path) -> Result<PathBuf, TransportError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(TransportError::Io(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    "SSH control directory must be a non-symlink directory",
                )));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(err) => return Err(err.into()),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let pre = std::fs::symlink_metadata(dir)?;
        if pre.file_type().is_symlink() || !pre.file_type().is_dir() {
            return Err(TransportError::Io(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "SSH control directory must be a non-symlink directory",
            )));
        }
        // SAFETY: `libc::geteuid()` is a standard POSIX query with no pointer invariants.
        let my_uid = unsafe { libc::geteuid() };
        if pre.uid() != my_uid {
            return Err(TransportError::Io(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "SSH control directory is not owned by the current user",
            )));
        }
        if (pre.permissions().mode() & 0o777) != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let post = std::fs::symlink_metadata(dir)?;
        if post.file_type().is_symlink()
            || !post.file_type().is_dir()
            || post.uid() != my_uid
            || (post.permissions().mode() & 0o777) != 0o700
        {
            return Err(TransportError::Io(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "SSH control directory failed owner/0700 verification",
            )));
        }
    }

    Ok(dir.to_path_buf())
}

pub(crate) fn default_control_dir() -> Result<PathBuf, TransportError> {
    #[cfg(unix)]
    {
        const SOCKET_SUFFIX_RESERVE: usize = 15; // "/s-" + 12 hex chars
        let max_dir_bytes = MAX_CONTROL_SOCKET_PATH_BYTES.saturating_sub(SOCKET_SUFFIX_RESERVE);
        let env_candidate = |var: &str, rel: &[&str]| -> Option<PathBuf> {
            let raw = std::env::var_os(var)?;
            if raw.is_empty() {
                return None;
            }
            let base = PathBuf::from(raw);
            if !base.is_absolute() {
                return None;
            }
            let mut path = base;
            for seg in rel {
                path.push(seg);
            }
            (path.as_os_str().len() <= max_dir_bytes).then_some(path)
        };
        let candidate = env_candidate("XDG_RUNTIME_DIR", &["sage-ssh"])
            .or_else(|| env_candidate("HOME", &[".sage", "run", "ssh"]))
            .unwrap_or_else(|| {
                // SAFETY: `libc::geteuid()` is a standard POSIX query with no pointer invariants.
                let uid = unsafe { libc::geteuid() };
                PathBuf::from(format!("/tmp/sage-{uid}-ssh"))
            });
        ensure_secure_control_dir(&candidate)
    }
    #[cfg(not(unix))]
    {
        Err(TransportError::Io(std::io::Error::new(
            ErrorKind::Unsupported,
            "SSH ControlMaster sockets are unsupported on this platform",
        )))
    }
}
