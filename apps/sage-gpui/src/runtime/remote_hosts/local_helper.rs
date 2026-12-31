use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use sage_core::sync::lock;
use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_remote_transport::bootstrap::{
    LocalHelper, MAX_HOST_BINARY_BYTES, arch_slug, os_slug, sha256_hex,
};

use sage_remote_transport::helper_cache::HelperCache;

type KnownFile = (u64, SystemTime, String);

static KNOWN_FILES: LazyLock<Mutex<HashMap<PathBuf, KnownFile>>> = LazyLock::new(Mutex::default);

fn known_sha256(path: &Path, meta: &Metadata) -> std::io::Result<String> {
    let (size, modified) = (meta.len(), meta.modified()?);
    if let Some((known_size, known_modified, sha256)) = lock(&KNOWN_FILES).get(path)
        && (*known_size, *known_modified) == (size, modified)
    {
        return Ok(sha256.clone());
    }
    let sha256 = sha256_hex(&std::fs::read(path)?);
    lock(&KNOWN_FILES).insert(path.to_owned(), (size, modified, sha256.clone()));
    Ok(sha256)
}

/// Computes a fast cached SHA-256 hint for the local helper binary matching this host's OS/arch
/// (used to key verified remote helper probes without re-hashing unchanged binaries, `#1413`).
pub(super) fn hint_local_helper_sha256(
    profile_dir: &Path,
    current_exe: Option<&Path>,
    cache: &HelperCache,
) -> Option<String> {
    let os = sage_host_runtime::current_os_kind();
    let arch = sage_host_runtime::current_arch();
    let ending = if os == RemoteOsKind::Windows {
        ".exe"
    } else {
        ""
    };
    let file_name = format!("sage-host-{}-{}{ending}", os_slug(os), arch_slug(arch));
    let mut candidates = Vec::with_capacity(4);
    if let Ok(explicit) = std::env::var(format!(
        "SAGE_HOST_BIN_{}_{}",
        os_slug(os).to_ascii_uppercase(),
        arch_slug(arch).to_ascii_uppercase()
    )) {
        candidates.push(PathBuf::from(explicit));
    }
    candidates.push(profile_dir.join("remote-bins").join(&file_name));
    if let Some(dir) = current_exe.and_then(|p| p.parent()) {
        candidates.push(dir.join(&file_name));
        candidates.push(dir.join(format!("sage-host{ending}")));
    }
    for path in candidates {
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
            && meta.len() > 0
            && (meta.len() as usize) <= MAX_HOST_BINARY_BYTES
            && let Ok(sha) = cache.sha256_file(&path)
        {
            return Some(sha);
        }
    }
    None
}

pub(super) fn find_local_helper(
    profile_dir: &Path,
    current_exe: Option<&Path>,
    os: RemoteOsKind,
    arch: RemoteArch,
) -> Result<LocalHelper, String> {
    let ending = if os == RemoteOsKind::Windows {
        ".exe"
    } else {
        ""
    };
    let file_name = format!("sage-host-{}-{}{ending}", os_slug(os), arch_slug(arch));
    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var(format!(
        "SAGE_HOST_BIN_{}_{}",
        os_slug(os).to_ascii_uppercase(),
        arch_slug(arch).to_ascii_uppercase()
    )) {
        candidates.push(PathBuf::from(explicit));
    }
    let in_profile = profile_dir.join("remote-bins").join(&file_name);
    candidates.push(in_profile.clone());
    if let Some(dir) = current_exe.and_then(|p| p.parent()) {
        candidates.push(dir.join(&file_name));
        let same_target =
            os == sage_host_runtime::current_os_kind() && arch == sage_host_runtime::current_arch();
        if same_target {
            candidates.push(dir.join(format!("sage-host{ending}")));
        }
    }
    let mut oversized_note: Option<String> = None;
    for path in candidates {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        if meta.len() as usize > MAX_HOST_BINARY_BYTES {
            let size_mb = (meta.len() as f64) / (1024.0 * 1024.0);
            let limit_mb = MAX_HOST_BINARY_BYTES / (1024 * 1024);
            oversized_note = Some(format!(
                "Found sage-host binary at {}, but it is {:.1} MB (exceeds the {limit_mb} MB upload limit). Build a release binary or install it on the remote host manually.",
                path.display(),
                size_mb
            ));
            continue;
        }
        if let Ok(sha256_hex) = known_sha256(&path, &meta) {
            return Ok(LocalHelper { path, sha256_hex });
        }
    }
    Err(oversized_note.unwrap_or_else(|| {
        format!(
            "Sage has no helper for this kind of host yet. Build `sage-host` on a machine of the same kind, save the file here as {}, then try again",
            in_profile.display()
        )
    }))
}
