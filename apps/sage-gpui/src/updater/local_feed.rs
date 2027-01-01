//! Local staged update folder discovery (supports release archives and direct binaries).

use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::archive::sha256_of_binary_in_archive;
use super::{
    CurrentBuild, OfferLocation, PlatformAsset, ReleaseOffer, UpdateCheckOutcome, UpdateError,
    is_hex_sha256, sha256_file, short_hash,
};

pub(super) const MAX_CHECKSUM_BYTES: usize = 512 * 1024;

pub fn parse_sha256_for_asset(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if is_hex_sha256(trimmed) {
            return Some(trimmed.to_ascii_lowercase());
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(hash), Some(file)) = (parts.next(), parts.next())
            && is_hex_sha256(hash)
        {
            let clean = file
                .trim_start_matches('*')
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(file);
            if clean == asset_name {
                return Some(hash.to_ascii_lowercase());
            }
        }
    }
    None
}

pub(super) fn check_local_folder(
    dir: &Path,
    current: &CurrentBuild,
    asset: PlatformAsset,
    cancel: &AtomicBool,
) -> Result<UpdateCheckOutcome, UpdateError> {
    if !dir.is_dir() {
        return Err(UpdateError::NoMatchingAsset(format!(
            "Update folder does not exist: {}",
            dir.display()
        )));
    }
    let source_tag = read_local_text_limited(&dir.join("source.txt"), 128)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let pick_ver = |sha: &str| {
        source_tag
            .as_deref()
            .map(short_hash)
            .unwrap_or_else(|| short_hash(sha))
            .to_owned()
    };
    let archive_path = dir.join(asset.archive_name());
    if archive_path.is_file() {
        let actual_sha = sha256_file(&archive_path)?;
        let expected_sha =
            read_local_sha256(dir, asset.archive_name())?.unwrap_or_else(|| actual_sha.clone());
        if expected_sha == actual_sha
            && let Some(cur_sha) = current.exe_sha256.as_deref()
            && sha256_of_binary_in_archive(
                &archive_path,
                asset.binary_name(),
                asset.is_zip(),
                cancel,
            )?
            .as_deref()
                == Some(cur_sha)
        {
            return Ok(UpdateCheckOutcome::UpToDate);
        }
        let version = pick_ver(&expected_sha);
        return Ok(UpdateCheckOutcome::Available(ReleaseOffer {
            label: format!("Staged package ({version})"),
            version,
            location: OfferLocation::LocalArchive(archive_path.clone()),
            expected_sha256: expected_sha,
            expected_bytes: Some(fs::metadata(&archive_path)?.len()),
            release_url: None,
        }));
    }
    let binary_path = dir.join(asset.binary_name());
    if binary_path.is_file() {
        let actual_sha = sha256_file(&binary_path)?;
        let expected_sha =
            read_local_sha256(dir, asset.binary_name())?.unwrap_or_else(|| actual_sha.clone());
        if current.exe_sha256.as_deref() == Some(actual_sha.as_str()) && expected_sha == actual_sha
        {
            return Ok(UpdateCheckOutcome::UpToDate);
        }
        let version = pick_ver(&expected_sha);
        return Ok(UpdateCheckOutcome::Available(ReleaseOffer {
            label: format!("Local build ({version})"),
            version,
            location: OfferLocation::LocalBinary(binary_path.clone()),
            expected_sha256: expected_sha,
            expected_bytes: Some(fs::metadata(&binary_path)?.len()),
            release_url: None,
        }));
    }
    Err(UpdateError::NoMatchingAsset(format!(
        "No {} or {} found in {}.",
        asset.archive_name(),
        asset.binary_name(),
        dir.display()
    )))
}

fn read_local_sha256(dir: &Path, target_name: &str) -> Result<Option<String>, UpdateError> {
    let names = [
        format!("{target_name}.sha256"),
        "SHA256SUMS.txt".to_owned(),
        "SHA256SUMS".to_owned(),
        "sha256sums.txt".to_owned(),
    ];
    for name in names {
        if let Some(text) = read_local_text_limited(&dir.join(name), MAX_CHECKSUM_BYTES)
            && let Some(sha) = parse_sha256_for_asset(&text, target_name)
        {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

fn read_local_text_limited(path: &Path, max_bytes: usize) -> Option<String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(max_bytes as u64).read_to_string(&mut buf).ok()?;
    Some(buf)
}
