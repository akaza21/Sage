//! Pure path classification, prefix matching, and bounded-map pruning helpers
//! for `dir_cache` (`#1406`).

use std::{collections::HashMap, hash::Hash};

const CASE_INSENSITIVE_RULES: bool = cfg!(any(windows, target_os = "macos"));

/// Returns true when `name` matches one of Sage's own atomic-save temporary
/// filenames (`<dot><name>.sage-<uuid>.tmp`, `.sage-write-<uuid>.tmp`, or
/// `.sage-acp-<uuid>.tmp`).
pub fn is_sage_atomic_temp_name(name: &str) -> bool {
    let Some(stem) = name.strip_prefix('.').and_then(|s| s.strip_suffix(".tmp")) else {
        return false;
    };
    if let Some(uuid) = stem
        .strip_prefix("sage-write-")
        .or_else(|| stem.strip_prefix("sage-acp-"))
    {
        return is_uuid_hex(uuid);
    }
    stem.rsplit_once(".sage-")
        .is_some_and(|(prefix, uuid)| !prefix.is_empty() && is_uuid_hex(uuid))
}

/// Returns true when the basename of `relative_path` is a Sage atomic-save temp file.
pub fn is_sage_atomic_temp_path(relative_path: &str) -> bool {
    let basename = relative_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(relative_path);
    is_sage_atomic_temp_name(basename)
}

/// Returns true when `relative_path` affects ignore or repository boundary rules
/// (`.gitignore`, `.ignore`, `.git`, `.git/info/exclude`, or `.git/commondir`).
pub fn is_ignore_or_repo_rule_path(relative_path: &str) -> bool {
    let normalized = normalize_rel(relative_path);
    if normalized.is_empty() {
        return false;
    }
    let eq = |a: &str, b: &str| {
        if CASE_INSENSITIVE_RULES {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    if eq(basename, ".gitignore") || eq(basename, ".ignore") || eq(basename, ".git") {
        return true;
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    parts
        .windows(3)
        .any(|w| eq(w[0], ".git") && eq(w[1], "info") && eq(w[2], "exclude"))
        || parts
            .windows(2)
            .any(|w| eq(w[0], ".git") && eq(w[1], "commondir"))
}

pub(super) fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_owned()
}

pub(super) fn parent_rel(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(super) fn path_within(candidate: &str, dir: &str) -> bool {
    if dir.is_empty() {
        return true;
    }
    candidate == dir
        || candidate
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn trim_map_to_cap<K, V>(
    map: &mut HashMap<K, V>,
    max_entries: usize,
    used_seq: impl Fn(&V) -> u64,
) where
    K: Eq + Hash + Clone,
{
    if map.len() <= max_entries {
        return;
    }
    let excess = map.len() - max_entries;
    let mut ranked: Vec<(u64, K)> = map
        .iter()
        .map(|(key, value)| (used_seq(value), key.clone()))
        .collect();
    ranked.sort_unstable_by_key(|(seq, _)| *seq);
    for (_, key) in ranked.into_iter().take(excess) {
        map.remove(&key);
    }
}

fn is_uuid_hex(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(idx, byte)| match idx {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}
