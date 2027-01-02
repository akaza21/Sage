use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use super::{
    CurrentBuild, INSTALL_RECEIPT_FILE, InstallReceipt, StagedUpdate, UpdateError,
    UpdateStartupNotice, sha256_file, verify_sha256, write_file_atomic,
};

const MAX_RECEIPT_BYTES: u64 = 16 * 1024;

pub fn verify_staged_update(staged: &StagedUpdate) -> Result<(), UpdateError> {
    let not_symlink = |p: &Path| {
        fs::symlink_metadata(p)
            .map_err(UpdateError::from)
            .and_then(|m| {
                if m.file_type().is_symlink() || !m.is_file() {
                    Err(UpdateError::InvalidArchive(format!(
                        "staged file invalid: {}",
                        p.display()
                    )))
                } else {
                    Ok(())
                }
            })
    };
    if fs::symlink_metadata(&staged.staged_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::InvalidArchive(
            "refusing symlinked staging directory".into(),
        ));
    }
    not_symlink(&staged.staged_binary)?;
    verify_sha256(&staged.binary_sha256, &sha256_file(&staged.staged_binary)?)?;
    let mut disk_helpers = Vec::new();
    for entry in fs::read_dir(&staged.staged_dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("sage-host-"))
        {
            not_symlink(&path)?;
            disk_helpers.push(path);
        }
    }
    disk_helpers.sort();
    let mut expected_paths: Vec<&Path> = staged
        .helper_binaries
        .iter()
        .map(|h| h.path.as_path())
        .collect();
    expected_paths.sort();
    if disk_helpers.len() != expected_paths.len()
        || disk_helpers
            .iter()
            .zip(expected_paths.iter())
            .any(|(a, b)| a.as_path() != *b)
    {
        return Err(UpdateError::InvalidArchive(
            "staged helper set changed after verification".into(),
        ));
    }
    for helper in &staged.helper_binaries {
        verify_sha256(&helper.sha256, &sha256_file(&helper.path)?)?;
    }
    Ok(())
}

pub fn write_install_receipt(
    profile_dir: &Path,
    receipt: &InstallReceipt,
) -> Result<(), UpdateError> {
    let payload = serde_json::to_vec(receipt).map_err(|e| UpdateError::Io(e.to_string()))?;
    write_file_atomic(&profile_dir.join(INSTALL_RECEIPT_FILE), &payload)
}

pub fn read_install_receipt(profile_dir: &Path) -> Option<InstallReceipt> {
    let path = profile_dir.join(INSTALL_RECEIPT_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let file = File::open(&path).ok()?;
    let mut raw = String::new();
    file.take(MAX_RECEIPT_BYTES).read_to_string(&mut raw).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn prune_stale_staged_dirs(profile_dir: &Path) {
    let staged_root = profile_dir.join("updates").join("staged");
    if fs::symlink_metadata(&staged_root).is_ok_and(|m| m.file_type().is_symlink()) {
        return;
    }
    let Ok(entries) = fs::read_dir(&staged_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir()) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

pub fn reconcile_startup_install_receipt(
    profile_dir: &Path,
    current: &CurrentBuild,
) -> Option<UpdateStartupNotice> {
    let receipt = read_install_receipt(profile_dir)?;
    let _ = fs::remove_file(profile_dir.join(INSTALL_RECEIPT_FILE));
    prune_stale_staged_dirs(profile_dir);
    let prev_path = PathBuf::from(format!("{}.prev", receipt.target_exe));
    let matched = current
        .exe_sha256
        .as_deref()
        .is_some_and(|sha| sha.eq_ignore_ascii_case(&receipt.target_sha256));
    if matched {
        let _ = fs::remove_file(&prev_path);
        cleanup_prev_helpers(Path::new(&receipt.target_exe));
        Some(UpdateStartupNotice::Succeeded {
            version: receipt.target_version,
        })
    } else {
        let on_previous = current
            .exe_sha256
            .as_deref()
            .zip(receipt.from_sha256.as_deref())
            .is_some_and(|(cur, prev)| cur.eq_ignore_ascii_case(prev));
        let detail = if on_previous {
            "Sage restarted on the previous build; the update did not replace the executable."
        } else {
            "The installed build does not match the update."
        };
        Some(UpdateStartupNotice::Failed {
            target_version: receipt.target_version,
            detail: detail.to_owned(),
        })
    }
}

fn cleanup_prev_helpers(target_exe: &Path) {
    let Some(parent) = target_exe.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("sage-host-") && n.ends_with(".prev"))
        {
            let _ = fs::remove_file(path);
        }
    }
}
