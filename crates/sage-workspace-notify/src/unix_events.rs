#[cfg(any(target_os = "linux", test))]
use std::collections::HashMap;
#[cfg(test)]
use std::path::{Path, PathBuf};

#[cfg(test)]
use super::reject;
use super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, WorkspaceNotifyError, relative_from_notify_name,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnixWatchKind {
    Created,
    Deleted,
    Changed,
    RenamedOld,
    RenamedNew,
    Overflow,
}

pub fn unix_watch_delivery(
    name: Option<&str>,
    kind: UnixWatchKind,
) -> Result<(String, u32), WorkspaceNotifyError> {
    let Some(name) = name.filter(|_| kind != UnixWatchKind::Overflow) else {
        return Ok((OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION));
    };
    let relative = relative_from_notify_name(name)?;
    let action = match kind {
        UnixWatchKind::Created => 1,
        UnixWatchKind::Deleted => 2,
        UnixWatchKind::Changed => 3,
        UnixWatchKind::RenamedOld => 4,
        UnixWatchKind::RenamedNew => 5,
        UnixWatchKind::Overflow => OVERFLOW_NOTIFY_ACTION,
    };
    Ok((relative, action))
}

#[cfg(any(target_os = "linux", test))]
pub(super) const IN_MODIFY: u32 = 0x0000_0002;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_ATTRIB: u32 = 0x0000_0004;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_MOVED_FROM: u32 = 0x0000_0040;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_MOVED_TO: u32 = 0x0000_0080;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_CREATE: u32 = 0x0000_0100;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_DELETE: u32 = 0x0000_0200;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_Q_OVERFLOW: u32 = 0x0000_4000;

#[cfg(any(target_os = "linux", test))]
pub(super) fn unix_kind_from_inotify_mask(mask: u32) -> UnixWatchKind {
    if mask & IN_Q_OVERFLOW != 0 {
        UnixWatchKind::Overflow
    } else if mask & IN_CREATE != 0 {
        UnixWatchKind::Created
    } else if mask & IN_DELETE != 0 {
        UnixWatchKind::Deleted
    } else if mask & IN_MOVED_FROM != 0 {
        UnixWatchKind::RenamedOld
    } else if mask & IN_MOVED_TO != 0 {
        UnixWatchKind::RenamedNew
    } else if mask & (IN_MODIFY | IN_ATTRIB) != 0 {
        UnixWatchKind::Changed
    } else {
        UnixWatchKind::Overflow
    }
}

#[cfg(any(target_os = "linux", test))]
const INOTIFY_EVENT_BYTES: usize = 16;

#[cfg(any(target_os = "linux", test))]
pub(super) const IN_DELETE_SELF: u32 = 0x0000_0400;
#[cfg(any(target_os = "linux", test))]
pub(super) const IN_MOVE_SELF: u32 = 0x0000_0800;
#[cfg(any(target_os = "linux", test))]
const IN_UNMOUNT: u32 = 0x0000_2000;
#[cfg(any(target_os = "linux", test))]
const IN_IGNORED: u32 = 0x0000_8000;
#[cfg(any(target_os = "linux", test))]
const IN_ISDIR: u32 = 0x4000_0000;

/// A `None` folder has a path that is not UTF-8, or its descriptor is shared
/// by two paths: its events are delivered as an overflow resync rather than
/// under a wrong name.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug)]
pub(super) struct InotifyFolders {
    /// Each watch's folder relative to the root with `/` separators; empty for the root.
    by_watch: HashMap<i32, Option<String>>,
    subfolders: bool,
}

#[cfg(any(target_os = "linux", test))]
impl InotifyFolders {
    pub(super) fn new(subfolders: bool) -> Self {
        Self {
            by_watch: HashMap::new(),
            subfolders,
        }
    }

    pub(super) fn record(&mut self, watch: i32, relative: Option<String>) {
        self.by_watch
            .entry(watch)
            .and_modify(|known| {
                if *known != relative {
                    *known = None;
                }
            })
            .or_insert(relative);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn len(&self) -> usize {
        self.by_watch.len()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn remove_subtree(&mut self, prefix: &str) -> Vec<i32> {
        let doomed: Vec<i32> = self
            .by_watch
            .iter()
            .filter_map(|(&wd, rel)| {
                let rel = rel.as_deref()?;
                let under = rel == prefix
                    || rel
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'));
                under.then_some(wd)
            })
            .collect();
        for wd in &doomed {
            self.by_watch.remove(wd);
        }
        doomed
    }

    #[cfg(target_os = "linux")]
    pub(super) fn dropped_from(&self, next: &Self) -> Vec<i32> {
        self.by_watch
            .keys()
            .filter(|watch| !next.by_watch.contains_key(watch))
            .copied()
            .collect()
    }

    fn needs_full_rewatch(&self, watch: i32, mask: u32) -> bool {
        self.subfolders
            && (mask & IN_Q_OVERFLOW != 0
                || (mask & IN_WATCH_GONE != 0 && self.by_watch.contains_key(&watch)))
    }

    /// The tail of a watch this notifier already removed. Its preceding
    /// rewatch/resync covered these records, including directory events.
    fn stale(&self, watch: i32, mask: u32) -> bool {
        mask & IN_Q_OVERFLOW == 0
            && !self.by_watch.contains_key(&watch)
            && (self.subfolders || mask & IN_WATCH_GONE != 0)
    }

    /// Use the parent's named event for subfolder deletion or movement, avoiding
    /// multiple resyncs for one operation (possibly across reads). A client
    /// could otherwise recreate a folder after the first resync, mistake a
    /// queued deletion resync for its creation, and write before it is watched.
    /// Keep self events for the root, ambiguous mappings, and unmounts. Attribute
    /// changes also need self events: a mount root's namespace parent does not
    /// receive them.
    fn lifecycle_reported_by_parent(&self, watch: i32, mask: u32, unnamed: bool) -> bool {
        self.subfolders
            && unnamed
            && mask & (IN_UNMOUNT | IN_Q_OVERFLOW) == 0
            && mask & (IN_DELETE_SELF | IN_MOVE_SELF | IN_IGNORED) != 0
            && matches!(self.by_watch.get(&watch), Some(Some(path)) if !path.is_empty())
    }
}

#[cfg(any(target_os = "linux", test))]
const IN_WATCH_GONE: u32 = IN_DELETE_SELF | IN_MOVE_SELF | IN_UNMOUNT | IN_IGNORED;

/// `None` when either part is not UTF-8.
#[cfg(target_os = "linux")]
pub(super) fn inotify_child_relative(parent: Option<&str>, name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    Some(match parent? {
        "" => name.to_string(),
        parent => format!("{parent}/{name}"),
    })
}

/// When `rewatch` is set, the caller must watch the folder tree again before
/// it delivers, since the trailing resync stands for every change from the
/// tree change on.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct InotifyBatch {
    pub(super) deliveries: Vec<(String, u32)>,
    pub(super) created_dirs: Vec<String>,
    pub(super) removed_dirs: Vec<String>,
    pub(super) rewatch: bool,
}

#[cfg(any(target_os = "linux", test))]
fn inotify_u32(buffer: &[u8], start: usize) -> Option<u32> {
    buffer
        .get(start..start.checked_add(4)?)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn unix_watch_deliveries_from_inotify_bytes(
    buffer: &[u8],
    folders: &InotifyFolders,
) -> InotifyBatch {
    let mut offset = 0_usize;
    let mut deliveries = Vec::new();
    let mut created_dirs = Vec::new();
    let mut removed_dirs = Vec::new();
    let mut rewatch = false;
    while offset
        .checked_add(INOTIFY_EVENT_BYTES)
        .is_some_and(|end| end <= buffer.len())
    {
        let (Some(wd), Some(mask), Some(name_len)) = (
            inotify_u32(buffer, offset).map(|wd| wd as i32),
            inotify_u32(buffer, offset + 4),
            inotify_u32(buffer, offset + 12).and_then(|len| usize::try_from(len).ok()),
        ) else {
            break;
        };
        let name_start = offset + INOTIFY_EVENT_BYTES;
        let Some(name_end) = name_start.checked_add(name_len) else {
            break;
        };
        if name_end > buffer.len() {
            break;
        }
        offset = name_end;
        let unnamed = name_len == 0 || buffer[name_start] == 0;
        if folders.stale(wd, mask) || folders.lifecycle_reported_by_parent(wd, mask, unnamed) {
            continue;
        }
        if rewatch || folders.needs_full_rewatch(wd, mask) {
            rewatch = true;
            continue;
        }
        let name = if name_len == 0 {
            None
        } else {
            let raw = &buffer[name_start..name_end];
            let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            std::str::from_utf8(&raw[..end])
                .ok()
                .filter(|name| !name.is_empty())
        };
        let kind = unix_kind_from_inotify_mask(mask);
        let path = match folders.by_watch.get(&wd) {
            Some(Some(folder)) if folder.is_empty() => name.map(str::to_string),
            // A known folder can report its own changes without a child name.
            // Give these a path instead of a resync that could be mistaken for
            // a later lifecycle acknowledgement when records span reads.
            Some(Some(folder)) if unnamed && kind == UnixWatchKind::Changed => Some(folder.clone()),
            Some(Some(folder)) => name.map(|name| format!("{folder}/{name}")),
            _ => None,
        };
        if folders.subfolders
            && (mask & IN_ISDIR != 0)
            && (mask & (IN_CREATE | IN_MOVED_TO | IN_DELETE | IN_MOVED_FROM) != 0)
        {
            if let Some(dir_path) = path.as_deref() {
                if let Ok(delivery) = unix_watch_delivery(Some(dir_path), kind) {
                    deliveries.push(delivery);
                }
                if mask & (IN_CREATE | IN_MOVED_TO) != 0 {
                    created_dirs.push(dir_path.to_owned());
                } else {
                    removed_dirs.push(dir_path.to_owned());
                }
            } else {
                rewatch = true;
            }
            continue;
        }
        if let Ok(delivery) = unix_watch_delivery(path.as_deref(), kind) {
            deliveries.push(delivery);
        }
    }
    if rewatch {
        created_dirs.clear();
        removed_dirs.clear();
        // A tree resync also covers any earlier ambiguous-path notice in
        // this read. Publish one acknowledgement of the rebuilt tree.
        deliveries.retain(|(_, action)| *action != OVERFLOW_NOTIFY_ACTION);
        deliveries.push((OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION));
    }
    InotifyBatch {
        deliveries,
        created_dirs,
        removed_dirs,
        rewatch,
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) const MAX_UNIX_WATCH_DIRECTORIES: usize = 4096;

#[cfg(any(not(windows), test))]
pub(super) type SkipFolder = fn(top_level: bool, name: &std::ffi::OsStr) -> bool;

#[cfg(not(windows))]
pub(super) fn skip_git_folder(top_level: bool, name: &std::ffi::OsStr) -> bool {
    top_level && name != "refs"
}

#[cfg(any(not(windows), test))]
pub(super) fn skip_checkout_folder(_top_level: bool, name: &std::ffi::OsStr) -> bool {
    sage_workspace::directory_skip::skip_workspace_directory_name(name)
        || sage_workspace::directory_skip::is_fast_collapse_watch_dir(name)
}

#[cfg(any(target_os = "linux", test))]
pub(super) const MAX_UNIX_WATCH_ENTRIES: u64 = sage_workspace::file_walk::MAX_WORKSPACE_FILES;

#[cfg(test)]
pub(super) fn bounded_watch_directories(
    root: &Path,
    skip: SkipFolder,
) -> Result<(Vec<PathBuf>, bool), WorkspaceNotifyError> {
    bounded_watch_directories_within(
        root,
        skip,
        MAX_UNIX_WATCH_ENTRIES,
        MAX_UNIX_WATCH_DIRECTORIES,
    )
}

#[cfg(test)]
fn bounded_watch_directories_within(
    root: &Path,
    skip: SkipFolder,
    max_entries: u64,
    max_directories: usize,
) -> Result<(Vec<PathBuf>, bool), WorkspaceNotifyError> {
    let root = root
        .canonicalize()
        .map_err(|_| reject("notify-substituted"))?;
    if !root.is_dir() {
        return Err(reject("notify-substituted"));
    }
    let mut found = vec![root];
    let mut index = 0_usize;
    let mut examined = 0_u64;
    let mut truncated = false;
    while index < found.len() {
        let current = found[index].clone();
        index += 1;
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            examined += 1;
            if sage_workspace::file_walk::walk_over_cap(examined, max_entries) {
                truncated = true;
                break;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() || !file_type.is_dir() {
                continue;
            }
            if skip(index == 1, &entry.file_name()) {
                continue;
            }
            if found.len() >= max_directories {
                truncated = true;
                break;
            }
            found.push(entry.path());
        }
        if truncated {
            break;
        }
    }
    Ok((found, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inotify_record(wd: i32, mask: u32, name: &str) -> Vec<u8> {
        let mut name_bytes = name.as_bytes().to_vec();
        name_bytes.push(0);
        while !name_bytes.len().is_multiple_of(4) {
            name_bytes.push(0);
        }
        let mut bytes = vec![0_u8; INOTIFY_EVENT_BYTES];
        bytes[0..4].copy_from_slice(&wd.to_le_bytes());
        bytes[4..8].copy_from_slice(&mask.to_le_bytes());
        bytes[12..16].copy_from_slice(&(name_bytes.len() as u32).to_le_bytes());
        bytes.extend(name_bytes);
        bytes
    }

    #[test]
    fn inotify_delivery_joins_folders_normalizes_and_resyncs_on_overflow_or_tree_change() {
        let overflow = (OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
        assert_eq!(
            unix_watch_delivery(None, UnixWatchKind::Changed).unwrap(),
            overflow
        );
        assert_eq!(
            unix_watch_delivery(Some("src\\a.ts"), UnixWatchKind::Created).unwrap(),
            ("src/a.ts".into(), 1)
        );
        assert_eq!(
            unix_watch_delivery(Some("../escape"), UnixWatchKind::Created)
                .unwrap_err()
                .code(),
            "schema-invalid"
        );

        let mut folders = InotifyFolders::new(true);
        folders.record(1, Some(String::new()));
        folders.record(2, Some("src".into()));

        let mut buf = inotify_record(1, IN_CREATE, "main.ts");
        buf.extend(inotify_record(2, IN_MODIFY, "lib.ts"));
        buf.extend(inotify_record(-1, IN_Q_OVERFLOW, ""));
        assert_eq!(
            unix_watch_deliveries_from_inotify_bytes(&buf, &folders),
            InotifyBatch {
                deliveries: vec![
                    ("main.ts".into(), 1),
                    ("src/lib.ts".into(), 3),
                    overflow.clone()
                ],
                created_dirs: Vec::new(),
                removed_dirs: Vec::new(),
                rewatch: true,
            }
        );

        let dir_del = inotify_record(1, IN_ISDIR | IN_DELETE, "src");
        assert_eq!(
            unix_watch_deliveries_from_inotify_bytes(&dir_del, &folders),
            InotifyBatch {
                deliveries: vec![("src".into(), 2)],
                created_dirs: Vec::new(),
                removed_dirs: vec!["src".into()],
                rewatch: false,
            }
        );

        let dir_add = inotify_record(1, IN_ISDIR | IN_CREATE, "pkg");
        assert_eq!(
            unix_watch_deliveries_from_inotify_bytes(&dir_add, &folders),
            InotifyBatch {
                deliveries: vec![("pkg".into(), 1)],
                created_dirs: vec!["pkg".into()],
                removed_dirs: Vec::new(),
                rewatch: false,
            }
        );
    }

    #[test]
    fn bounded_watch_directories_enforce_caps_and_skip_ignored_dirs() {
        let root = sage_test_support::temp_dir::TestTempDir::new("sage-unix-watch");
        for name in ["src", ".git", "node_modules", "target"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        let (dirs, truncated) = bounded_watch_directories(&root, skip_checkout_folder).unwrap();
        assert!(!truncated);
        let below_root = dirs[1..].iter().filter_map(|path| path.file_name());
        assert_eq!(below_root.collect::<Vec<_>>(), ["src"]);

        let (capped, hit_cap) =
            bounded_watch_directories_within(&root, skip_checkout_folder, 2, 1).unwrap();
        assert!(hit_cap && capped.len() == 1);
    }
}
