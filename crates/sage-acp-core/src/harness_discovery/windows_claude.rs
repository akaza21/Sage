use std::path::{Path, PathBuf};

use super::validation::{authentic_harness_file, is_local_probe_root};

const FOLDERS_MAX: usize = 1024;

/// The newest Claude Code that the Claude desktop app keeps for itself. Its folder
/// `claude-code\<version>` is in the app's data folder, in the Store app's private copy of that
/// folder, or in `Claude-Data`, where each version has one more folder.
pub fn discover_windows_claude_desktop_bundle(local: &Path, roaming: &Path) -> Option<PathBuf> {
    let store = folders(&local.join("Packages"), "Claude_")
        .map(|package| package.join("LocalCache").join("Roaming").join("Claude"));
    let mut versions: Vec<_> = folders(&local.join("Claude-Data"), "anthropicpbc.claude_")
        .chain(store)
        .chain([roaming, local].map(|data| data.join("Claude")))
        .flat_map(|data| folders(&data.join("claude-code"), ""))
        .filter_map(|folder| Some((parse_semver(folder.file_name()?.to_str()?)?, folder)))
        .collect();
    versions.sort_by_key(|found| std::cmp::Reverse(found.0));
    versions.into_iter().find_map(|(_, version)| {
        std::iter::once(version.clone())
            .chain(folders(&version, ""))
            .map(|folder| folder.join("claude.exe"))
            .find(|program| authentic_harness_file(program, "claude.exe"))
    })
}

fn folders(parent: &Path, prefix: &'static str) -> impl Iterator<Item = PathBuf> + use<> {
    is_local_probe_root(parent)
        .then(|| std::fs::read_dir(parent).ok())
        .flatten()
        .into_iter()
        .flat_map(|entries| entries.take(FOLDERS_MAX).flatten())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(move |entry| {
            let name = entry.file_name();
            name.to_str()
                .and_then(|name| name.get(..prefix.len()))
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        })
        .map(|entry| entry.path())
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
