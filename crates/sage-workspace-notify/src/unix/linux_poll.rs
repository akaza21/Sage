use std::{
    collections::{HashMap, VecDeque, hash_map::DefaultHasher},
    ffi::{CStr, CString, OsStr},
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        raw::c_int,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::Path,
    time::{Duration, Instant, UNIX_EPOCH},
};

use super::super::unix_events::SkipFolder;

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
const ENOSPC_MAX_INTERVAL: Duration = Duration::from_secs(30);
const MAX_UNWATCHED_ROOTS: usize = 256;
const MAX_UNWATCHED_STAMPS: usize = 1024;
const POLL_DIRS_PER_TICK: usize = 128;
const MAX_DIR_CHILDREN_HASHED: usize = 512;

pub(super) fn next_enospc_interval(current: Duration) -> Duration {
    if current < Duration::from_secs(15) {
        Duration::from_secs(15)
    } else {
        ENOSPC_MAX_INTERVAL
    }
}

pub(super) fn schedule_timer(truncation: Truncation, enospc_interval: Duration) -> Option<Instant> {
    match truncation {
        Truncation::None => None,
        Truncation::Cap => Some(Instant::now() + CAP_POLL_INTERVAL),
        Truncation::Enospc => Some(Instant::now() + enospc_interval),
    }
}

fn watch_cstr(fd: c_int, path: &CStr, mask: u32) -> std::io::Result<c_int> {
    // SAFETY: `fd` is a live inotify descriptor and `path` is NUL-terminated for the call.
    let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
    if watch < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(watch)
}

pub(super) fn add_watch_on(fd: c_int, folder: &File, mask: u32) -> std::io::Result<c_int> {
    let path = CString::new(format!("/proc/self/fd/{}", folder.as_raw_fd()))
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "notify path"))?;
    watch_cstr(fd, &path, mask)
}

pub(super) fn add_path_watch(fd: c_int, root: &Path, mask: u32) -> std::io::Result<c_int> {
    let path = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "notify path"))?;
    watch_cstr(fd, &path, mask)
}

pub(super) fn open_inotify_fd() -> std::io::Result<c_int> {
    // SAFETY: `inotify_init1` takes only flags and returns a new descriptor or -1.
    let fd = unsafe { libc::inotify_init1(libc::O_CLOEXEC | libc::O_NONBLOCK) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(fd)
}

pub(super) fn close_fd(fd: c_int) {
    // SAFETY: caller exclusively owns `fd` and closes it once.
    unsafe { libc::close(fd) };
}

pub(super) fn poll_ready(
    inotify_fd: c_int,
    cancel_fd: c_int,
    next_resync: Option<Instant>,
) -> std::io::Result<bool> {
    let mut pollfds = [
        libc::pollfd {
            fd: inotify_fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: cancel_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: `pollfds` has 2 valid pollfd entries with live descriptors.
    let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), 2, poll_timeout_ms(next_resync)) };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(pollfds[0].revents & libc::POLLIN != 0)
}

pub(super) fn read_inotify(fd: c_int, buffer: &mut [u8]) -> std::io::Result<usize> {
    // SAFETY: `buffer` is writable for `buffer.len()` bytes and `fd` is live.
    let read_bytes = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
    if read_bytes < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(read_bytes as usize)
}

pub(super) fn rm_watch(fd: c_int, watch: c_int) {
    // SAFETY: `fd` is a live inotify descriptor and `watch` came from it.
    unsafe { libc::inotify_rm_watch(fd, watch) };
}

pub(super) fn open_subdir(root: &Path, rel: &str, skip: SkipFolder) -> Option<File> {
    let mut current = OpenOptions::new()
        .read(true)
        .custom_flags(FOLDER_FLAGS)
        .open(root)
        .ok()?;
    for (index, seg) in rel.split('/').filter(|s| !s.is_empty()).enumerate() {
        if skip(index == 0, OsStr::new(seg)) {
            return None;
        }
        let name = CString::new(seg.as_bytes()).ok()?;
        // SAFETY: `current` is an open directory descriptor and `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | FOLDER_FLAGS,
            )
        };
        if fd < 0 {
            return None;
        }
        // SAFETY: `openat` returned a newly owned file descriptor.
        current = unsafe { File::from_raw_fd(fd) };
    }
    Some(current)
}

pub(super) fn drain_unwatched<T>(
    current: Option<&str>,
    queue: &mut VecDeque<(File, Option<String>, T)>,
    out: &mut Vec<String>,
) {
    if let Some(rel) = current {
        out.push(rel.to_owned());
    }
    while let Some((_, rel, _)) = queue.pop_front() {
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
        prune_covered_roots(&mut roots);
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

    pub(super) fn sync_roots(&mut self, root: &Path, mut incoming: Vec<String>) {
        prune_covered_roots(&mut incoming);
        incoming.truncate(MAX_UNWATCHED_ROOTS);
        let under_any = |path: &str| incoming.iter().any(|r| is_under_root(path, r));
        self.stamps.retain(|path, _| under_any(path));
        self.frontier.retain(|path| under_any(path));
        let prev = std::mem::take(&mut self.roots);
        self.roots = prev.into_iter().filter(|r| incoming.contains(r)).collect();
        self.add_roots(root, incoming);
    }

    pub(super) fn add_roots(&mut self, root: &Path, mut incoming: Vec<String>) {
        prune_covered_roots(&mut incoming);
        for rel in incoming {
            if self
                .roots
                .iter()
                .any(|existing| is_under_root(&rel, existing))
            {
                continue;
            }
            self.roots.retain(|existing| !is_under_root(existing, &rel));
            if self.roots.len() >= MAX_UNWATCHED_ROOTS {
                break;
            }
            let full = if rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(&rel)
            };
            if self.stamps.len() < MAX_UNWATCHED_STAMPS
                && !self.stamps.contains_key(&rel)
                && let Some((stamp, _)) = dir_stamp(&full, false)
            {
                self.stamps.insert(rel.clone(), stamp);
            }
            if self.frontier.len() < MAX_UNWATCHED_STAMPS {
                self.frontier.push_back(rel.clone());
            }
            self.roots.push(rel);
        }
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

fn is_under_root(path: &str, root: &str) -> bool {
    root.is_empty()
        || path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn prune_covered_roots(roots: &mut Vec<String>) {
    roots.sort();
    roots.dedup();
    let mut kept: Vec<String> = Vec::with_capacity(roots.len());
    for rel in roots.drain(..) {
        if !kept.iter().any(|anc| is_under_root(&rel, anc)) {
            kept.push(rel);
        }
    }
    *roots = kept;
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

    #[test]
    fn unwatched_tracker_add_roots_preserves_existing_and_enospc_backs_off() {
        let dir = TestTempDir::new("sage-linux-unwatched-add-roots");
        fs::create_dir_all(dir.join("initial_unwatched/nested")).unwrap();
        fs::create_dir_all(dir.join("added_unwatched/nested")).unwrap();
        fs::write(dir.join("initial_unwatched/nested/a.rs"), "fn a() {}\n").unwrap();
        fs::write(dir.join("added_unwatched/nested/b.rs"), "fn b() {}\n").unwrap();

        let mut tracker = UnwatchedTracker::default();
        tracker.reset(&dir, vec!["initial_unwatched".into()]);
        tracker.add_roots(
            &dir,
            vec!["added_unwatched".into(), "initial_unwatched".into()],
        );
        assert!(!tracker.poll_changed(&dir));

        fs::write(dir.join("initial_unwatched/nested/c.rs"), "fn c() {}\n").unwrap();
        assert!(tracker.poll_changed(&dir));
        assert!(!tracker.poll_changed(&dir));

        fs::write(dir.join("added_unwatched/nested/d.rs"), "fn d() {}\n").unwrap();
        assert!(tracker.poll_changed(&dir));
        assert!(!tracker.poll_changed(&dir));

        let extra: Vec<String> = (0..300).map(|i| format!("extra_{i}")).collect();
        tracker.add_roots(&dir, extra);
        assert_eq!(tracker.roots.len(), MAX_UNWATCHED_ROOTS);

        assert_eq!(
            next_enospc_interval(ENOSPC_RESYNC_INTERVAL),
            Duration::from_secs(15)
        );
        assert_eq!(
            next_enospc_interval(Duration::from_secs(15)),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_enospc_interval(Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn unwatched_tracker_sync_roots_preserves_stamps_across_enospc_rewatches() {
        let dir = TestTempDir::new("sage-linux-enospc-sync-roots");
        fs::create_dir_all(dir.join("still_unwatched/nested")).unwrap();
        fs::create_dir_all(dir.join("recovered")).unwrap();
        fs::write(dir.join("still_unwatched/nested/a.rs"), "fn a() {}\n").unwrap();

        let mut tracker = UnwatchedTracker::default();
        tracker.reset(&dir, vec!["still_unwatched".into(), "recovered".into()]);
        assert!(!tracker.poll_changed(&dir));

        fs::write(dir.join("still_unwatched/nested/b.rs"), "fn b() {}\n").unwrap();
        tracker.sync_roots(&dir, vec!["still_unwatched".into()]);
        assert!(
            tracker.poll_changed(&dir),
            "sync_roots must preserve stamps for persistently unwatched dirs under ENOSPC"
        );
        assert!(!tracker.poll_changed(&dir));
    }

    #[test]
    fn unwatched_tracker_detects_change_in_last_of_sixty_sibling_folders() {
        let dir = TestTempDir::new("sage-linux-enospc-60-dirs");
        for idx in 0..60 {
            fs::create_dir_all(dir.join(format!("dir_{idx:02}"))).unwrap();
        }
        let mut tracker = UnwatchedTracker::default();
        let mut roots = vec![String::new()];
        roots.extend((0..29).map(|idx| format!("dir_{idx:02}")));
        tracker.reset(&dir, roots);
        assert_eq!(tracker.roots, vec![""]);

        assert!(!tracker.poll_changed(&dir));
        assert!(!tracker.poll_changed(&dir));

        fs::write(dir.join("dir_59/added.rs"), "pub fn last() {}\n").unwrap();
        assert!(
            tracker.poll_changed(&dir),
            "polling truncated root must detect changes in the last sibling folder"
        );
        assert!(!tracker.poll_changed(&dir));
    }
}
