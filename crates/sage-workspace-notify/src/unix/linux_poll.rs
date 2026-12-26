use std::{
    collections::{HashMap, VecDeque, hash_map::DefaultHasher},
    ffi::{CStr, CString},
    fs::{self, File},
    hash::{Hash, Hasher},
    os::{
        fd::{FromRawFd, IntoRawFd},
        raw::c_int,
    },
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

pub(super) const FOLDER_FLAGS: c_int = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK;

pub(super) struct Listing(*mut libc::DIR);

impl Listing {
    pub(super) fn open(folder: File) -> Option<Self> {
        let fd = folder.into_raw_fd();
        // SAFETY: `fd` was released from `folder`; `fdopendir` owns it on success.
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            // SAFETY: `fdopendir` failed, so `fd` is still owned here and closed once.
            unsafe { libc::close(fd) };
            return None;
        }
        Some(Self(stream))
    }

    pub(super) fn next_entry(&mut self) -> Option<(CString, u8)> {
        loop {
            // SAFETY: `self.0` is a live DIR stream owned by this `Listing`.
            let entry = unsafe { libc::readdir(self.0) };
            if entry.is_null() {
                return None;
            }
            // SAFETY: `readdir` returned a non-null entry whose `d_name` is NUL-terminated.
            let (name, kind) =
                unsafe { (CStr::from_ptr((*entry).d_name.as_ptr()), (*entry).d_type) };
            if name != c"." && name != c".." {
                return Some((name.to_owned(), kind));
            }
        }
    }

    pub(super) fn open_folder(&self, name: &CStr) -> Option<File> {
        // SAFETY: `self.0` is a live DIR stream and `name` is NUL-terminated for the call.
        let fd = unsafe {
            libc::openat(
                libc::dirfd(self.0),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | FOLDER_FLAGS,
            )
        };
        // SAFETY: `openat` returned a new descriptor that nothing else owns.
        (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        // SAFETY: `Listing` exclusively owns the DIR stream and closes it exactly once.
        unsafe { libc::closedir(self.0) };
    }
}

pub(super) const CAP_POLL_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const ENOSPC_RESYNC_INTERVAL: Duration = Duration::from_secs(5);
const MAX_UNWATCHED_ROOTS: usize = 256;
const MAX_UNWATCHED_STAMPS: usize = 1024;
const POLL_DIRS_PER_TICK: usize = 64;
const MAX_DIR_CHILDREN_HASHED: usize = 128;

pub(super) fn drain_unwatched(
    current: Option<&str>,
    queue: &mut VecDeque<(File, Option<String>)>,
    out: &mut Vec<String>,
) {
    if let Some(rel) = current {
        out.push(rel.to_owned());
    }
    while let Some((_, rel)) = queue.pop_front() {
        if let Some(rel) = rel {
            out.push(rel);
        }
    }
}

pub(super) fn poll_timeout_ms(next_resync: Option<std::time::Instant>) -> c_int {
    let Some(at) = next_resync else {
        return -1;
    };
    let remaining = at
        .saturating_duration_since(std::time::Instant::now())
        .as_millis();
    c_int::try_from(remaining.min(i32::MAX as u128)).unwrap_or(i32::MAX)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Truncation {
    None,
    Cap,
    Enospc,
}

#[derive(Default)]
pub(super) struct UnwatchedTracker {
    roots: Vec<String>,
    frontier: VecDeque<String>,
    stamps: HashMap<String, u64>,
}

impl UnwatchedTracker {
    pub(super) fn clear(&mut self) {
        self.roots.clear();
        self.frontier.clear();
        self.stamps.clear();
    }

    pub(super) fn reset(&mut self, root: &Path, mut roots: Vec<String>) {
        self.clear();
        roots.sort();
        roots.dedup();
        roots.truncate(MAX_UNWATCHED_ROOTS);
        for rel in &roots {
            let full = if rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(rel)
            };
            if let Some((stamp, _)) = dir_stamp(&full, false) {
                self.stamps.insert(rel.clone(), stamp);
            }
            self.frontier.push_back(rel.clone());
        }
        self.roots = roots;
    }

    pub(super) fn poll_changed(&mut self, root: &Path) -> bool {
        if self.roots.is_empty() {
            return false;
        }
        if self.frontier.is_empty() {
            self.frontier.extend(self.roots.iter().cloned());
        }
        let mut changed = false;
        for _ in 0..POLL_DIRS_PER_TICK {
            let Some(rel) = self.frontier.pop_front() else {
                break;
            };
            let full = if rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(&rel)
            };
            let Some((stamp, subdirs)) = dir_stamp(&full, true) else {
                if self.stamps.remove(&rel).is_some() {
                    changed = true;
                }
                continue;
            };
            let has_room = self.stamps.len() < MAX_UNWATCHED_STAMPS;
            match self.stamps.get_mut(&rel) {
                Some(prev) if *prev != stamp => {
                    *prev = stamp;
                    changed = true;
                }
                Some(_) => {}
                None if has_room => {
                    self.stamps.insert(rel.clone(), stamp);
                }
                None => {}
            }
            for sub in subdirs {
                if self.frontier.len() >= MAX_UNWATCHED_STAMPS {
                    break;
                }
                let child = if rel.is_empty() {
                    sub
                } else {
                    format!("{rel}/{sub}")
                };
                self.frontier.push_back(child);
            }
        }
        changed
    }
}

fn dir_stamp(dir: &Path, collect_subdirs: bool) -> Option<(u64, Vec<String>)> {
    let meta = fs::symlink_metadata(dir).ok()?;
    let mut hasher = DefaultHasher::new();
    meta.len().hash(&mut hasher);
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .hash(&mut hasher);
    let mut subdirs = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        let mut items: Vec<(String, bool, u64, Option<u128>)> = Vec::new();
        for entry in entries.flatten().take(MAX_DIR_CHILDREN_HASHED) {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name == ".git" || name == "node_modules" {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let is_dir = ft.is_dir();
            if is_dir && collect_subdirs {
                subdirs.push(name.clone());
            }
            let (len, mtime) = entry
                .metadata()
                .ok()
                .map(|m| {
                    (
                        m.len(),
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_nanos()),
                    )
                })
                .unwrap_or((0, None));
            items.push((name, is_dir, len, mtime));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items.hash(&mut hasher);
    }
    Some((hasher.finish(), subdirs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_test_support::temp_dir::TestTempDir;

    #[test]
    fn unwatched_tracker_is_silent_when_idle_and_reports_real_changes_once() {
        let dir = TestTempDir::new("sage-linux-unwatched-poll");
        fs::create_dir_all(dir.join("sub/nested")).unwrap();
        fs::write(dir.join("sub/nested/a.rs"), "fn a() {}\n").unwrap();

        let mut tracker = UnwatchedTracker::default();
        tracker.reset(&dir, vec!["sub".into()]);

        assert!(!tracker.poll_changed(&dir));
        assert!(!tracker.poll_changed(&dir));

        fs::write(dir.join("sub/nested/b.rs"), "fn b() {}\n").unwrap();
        assert!(tracker.poll_changed(&dir));
        assert!(!tracker.poll_changed(&dir));
    }
}
