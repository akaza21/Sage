use std::path::{Path, PathBuf};

use super::validation::{authentic_harness_file, is_local_probe_root};

const MAX_PACKAGE_DIRS: usize = 64;
const MAX_VERSION_DIRS: usize = 64;
const MAX_HASH_DIRS: usize = 32;
const PACKAGE_PREFIX: &str = "anthropicpbc.claude_";

/// Probes `%LOCALAPPDATA%\Claude-Data\anthropicpbc.claude_*\claude-code\<ver>\<hash>\claude.exe`,
/// selecting the highest valid semver `<ver>` folder containing an authentic `claude.exe`.
pub fn discover_windows_claude_desktop_bundle(local_app_data: &Path) -> Option<PathBuf> {
    if !is_local_probe_root(local_app_data) {
        return None;
    }
    let data_dir = local_app_data.join("Claude-Data");
    if !is_plain_dir(&data_dir) {
        return None;
    }
    let mut versioned: Vec<((u64, u64, u64), PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(&data_dir)
        .ok()?
        .take(MAX_PACKAGE_DIRS)
        .flatten()
    {
        let pkg_path = entry.path();
        let Some(pkg_name) = pkg_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !pkg_name.len().ge(&PACKAGE_PREFIX.len())
            || !pkg_name[..PACKAGE_PREFIX.len()].eq_ignore_ascii_case(PACKAGE_PREFIX)
            || !is_plain_dir(&pkg_path)
        {
            continue;
        }
        let code_dir = pkg_path.join("claude-code");
        if !is_plain_dir(&code_dir) {
            continue;
        }
        let Ok(ver_entries) = std::fs::read_dir(&code_dir) else {
            continue;
        };
        for ver_entry in ver_entries.take(MAX_VERSION_DIRS).flatten() {
            let ver_path = ver_entry.path();
            let Some(ver_name) = ver_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(semver) = parse_semver(ver_name) else {
                continue;
            };
            if is_plain_dir(&ver_path) {
                versioned.push((semver, ver_path));
            }
        }
    }
    versioned.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, ver_path) in versioned {
        let Ok(hash_entries) = std::fs::read_dir(&ver_path) else {
            continue;
        };
        for hash_entry in hash_entries.take(MAX_HASH_DIRS).flatten() {
            let hash_path = hash_entry.path();
            if !is_plain_dir(&hash_path) {
                continue;
            }
            let exe = hash_path.join("claude.exe");
            if authentic_harness_file(&exe, "claude.exe") {
                return Some(exe);
            }
        }
    }
    None
}

fn is_plain_dir(path: &Path) -> bool {
    is_local_probe_root(path)
        && std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let mut parts = raw.split('.');
    let major = parse_part(parts.next()?)?;
    let minor = parse_part(parts.next()?)?;
    let patch = parse_part(parts.next()?)?;
    parts.next().is_none().then_some((major, minor, patch))
}

fn parse_part(part: &str) -> Option<u64> {
    if part.is_empty() || part.len() > 10 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}
