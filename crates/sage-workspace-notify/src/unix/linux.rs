use std::{
    collections::VecDeque,
    ffi::{CStr, CString, OsStr},
    fs::{File, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        raw::c_int,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use sage_workspace::file_walk::walk_over_cap;

use super::super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, cancel::WatchCancel, unix_events,
};
use unix_events::SkipFolder;

const IN_CLOEXEC: c_int = libc::O_CLOEXEC;
const IN_NONBLOCK: c_int = libc::O_NONBLOCK;
const IN_WATCH_MASK: u32 = unix_events::IN_MODIFY
    | unix_events::IN_ATTRIB
    | unix_events::IN_MOVED_FROM
    | unix_events::IN_MOVED_TO
    | unix_events::IN_CREATE
    | unix_events::IN_DELETE
    | unix_events::IN_Q_OVERFLOW;
const IN_TREE_MASK: u32 = IN_WATCH_MASK | unix_events::IN_DELETE_SELF | unix_events::IN_MOVE_SELF;
const FOLDER_FLAGS: c_int = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK;
const READ_BUFFER_BYTES: usize = 64 * 1024;
const TRUNCATED_RESYNC_INTERVAL: Duration = Duration::from_secs(5);

type FolderId = (u64, u64);

pub struct Prepared {
    fd: c_int,
    root: PathBuf,
    root_id: Option<FolderId>,
    folders: unix_events::InotifyFolders,
    subfolders: Option<SkipFolder>,
    truncated: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // SAFETY: `Prepared` solely owns the inotify descriptor and closes it once.
        unsafe { libc::close(self.fd) };
    }
}

pub(super) fn prepare(root: &Path, subfolders: Option<SkipFolder>) -> std::io::Result<Prepared> {
    // SAFETY: `inotify_init1` takes only flags and returns a new descriptor or -1.
    let fd = unsafe { libc::inotify_init1(IN_CLOEXEC | IN_NONBLOCK) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut prepared = Prepared {
        fd,
        root: root.to_path_buf(),
        root_id: None,
        folders: unix_events::InotifyFolders::new(subfolders.is_some()),
        subfolders,
        truncated: false,
    };
    if let Some(skip) = subfolders {
        let (folders, root_id, truncated) = watch_tree(&prepared, skip)?;
        prepared.folders = folders;
        prepared.root_id = Some(root_id);
        prepared.truncated = truncated;
        return Ok(prepared);
    }
    let path = CString::new(prepared.root.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "notify path"))?;
    // SAFETY: `fd` is a live inotify descriptor and `path` is NUL-terminated for the call.
    let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), IN_WATCH_MASK) };
    if watch < 0 {
        return Err(std::io::Error::last_os_error());
    }
    prepared.folders.record(watch, Some(String::new()));
    Ok(prepared)
}

fn watch_tree(
    prepared: &Prepared,
    skip: SkipFolder,
) -> std::io::Result<(unix_events::InotifyFolders, FolderId, bool)> {
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(FOLDER_FLAGS)
        .open(&prepared.root)?;
    let metadata = root.metadata()?;
    let root_id = (metadata.dev(), metadata.ino());
    if prepared.root_id.is_some_and(|known| known != root_id) {
        return Err(std::io::Error::other("notify-substituted"));
    }
    let mut folders = unix_events::InotifyFolders::new(true);
    folders.record(add_watch_on(prepared.fd, &root)?, Some(String::new()));
    let mut queue = VecDeque::from([(root, Some(String::new()))]);
    let mut examined = 0_u64;
    let truncated = walk_children(prepared.fd, skip, &mut folders, &mut queue, &mut examined);
    Ok((folders, root_id, truncated))
}

fn walk_children(
    inotify_fd: c_int,
    skip: SkipFolder,
    folders: &mut unix_events::InotifyFolders,
    queue: &mut VecDeque<(File, Option<String>)>,
    examined: &mut u64,
) -> bool {
    let mut truncated = false;
    while let Some((folder, relative)) = queue.pop_front() {
        let Some(mut listing) = Listing::open(folder) else {
            continue;
        };
        while let Some((name, kind)) = listing.next_entry() {
            *examined += 1;
            if walk_over_cap(*examined, unix_events::MAX_UNIX_WATCH_ENTRIES) {
                return true;
            }
            if !matches!(kind, libc::DT_DIR | libc::DT_UNKNOWN)
                || skip(
                    relative.as_deref() == Some(""),
                    OsStr::from_bytes(name.to_bytes()),
                )
            {
                continue;
            }
            let Some(child) = listing.open_folder(&name) else {
                continue;
            };
            if folders.len() >= unix_events::MAX_UNIX_WATCH_DIRECTORIES {
                return true;
            }
            match add_watch_on(inotify_fd, &child) {
                Ok(watch) => {
                    let child_relative =
                        unix_events::inotify_child_relative(relative.as_deref(), name.to_bytes());
                    folders.record(watch, child_relative.clone());
                    queue.push_back((child, child_relative));
                }
                Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => {
                    return true;
                }
                Err(_) => continue,
            }
        }
    }
    truncated
}

fn add_subdir_tree(prepared: &mut Prepared, rel: &str, skip: SkipFolder) -> bool {
    let mut segments = rel
        .split('/')
        .filter(|s| !s.is_empty())
        .enumerate()
        .peekable();
    let Ok(mut current) = OpenOptions::new()
        .read(true)
        .custom_flags(FOLDER_FLAGS)
        .open(&prepared.root)
    else {
        return false;
    };
    while let Some((index, seg)) = segments.next() {
        if skip(index == 0, OsStr::new(seg)) {
            return false;
        }
        let Ok(name) = CString::new(seg.as_bytes()) else {
            return false;
        };
        // SAFETY: `current` is an open directory descriptor and `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | FOLDER_FLAGS,
            )
        };
        if fd < 0 {
            return false;
        }
        // SAFETY: `openat` returned a newly owned file descriptor.
        current = unsafe { File::from_raw_fd(fd) };
    }
    if prepared.folders.len() >= unix_events::MAX_UNIX_WATCH_DIRECTORIES {
        return true;
    }
    let watch = match add_watch_on(prepared.fd, &current) {
        Ok(watch) => watch,
        Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => return true,
        Err(_) => return false,
    };
    prepared.folders.record(watch, Some(rel.to_owned()));
    let mut queue = VecDeque::from([(current, Some(rel.to_owned()))]);
    let mut examined = 0_u64;
    walk_children(
        prepared.fd,
        skip,
        &mut prepared.folders,
        &mut queue,
        &mut examined,
    )
}

fn add_watch_on(fd: c_int, folder: &File) -> std::io::Result<c_int> {
    let path = CString::new(format!("/proc/self/fd/{}", folder.as_raw_fd()))
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "notify path"))?;
    // SAFETY: `fd` is a live inotify descriptor and `path` is NUL-terminated for the call.
    let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), IN_TREE_MASK) };
    if watch < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(watch)
}

struct Listing(*mut libc::DIR);

impl Listing {
    fn open(folder: File) -> Option<Self> {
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

    fn next_entry(&mut self) -> Option<(CString, u8)> {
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

    fn open_folder(&self, name: &CStr) -> Option<File> {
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

fn rewatch(prepared: &mut Prepared, skip: SkipFolder) -> std::io::Result<()> {
    let (next, _, truncated) = watch_tree(prepared, skip)?;
    for watch in prepared.folders.dropped_from(&next) {
        // SAFETY: `prepared.fd` is a live inotify descriptor and `watch` came from it.
        unsafe { libc::inotify_rm_watch(prepared.fd, watch) };
    }
    prepared.folders = next;
    prepared.truncated = truncated;
    Ok(())
}

fn poll_timeout_ms(next_resync: Option<Instant>) -> c_int {
    let Some(at) = next_resync else {
        return -1;
    };
    let remaining = at.saturating_duration_since(Instant::now()).as_millis();
    c_int::try_from(remaining.min(i32::MAX as u128)).unwrap_or(i32::MAX)
}

pub(super) fn run(
    mut prepared: Prepared,
    cancel: &WatchCancel,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    let mut next_resync = None;
    if prepared.truncated && !cancel.is_cancelled() {
        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
        next_resync = Some(Instant::now() + TRUNCATED_RESYNC_INTERVAL);
    }
    let mut buffer = vec![0_u8; READ_BUFFER_BYTES];
    let mut pollfds = [
        libc::pollfd {
            fd: prepared.fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: cancel.event_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    while !cancel.is_cancelled() {
        pollfds[0].revents = 0;
        pollfds[1].revents = 0;
        let timeout_ms = poll_timeout_ms(next_resync);
        // SAFETY: `pollfds` has 2 valid pollfd entries with live descriptors.
        let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), 2, timeout_ms) };
        if cancel.is_cancelled() {
            break;
        }
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if pollfds[0].revents & libc::POLLIN != 0 {
            // SAFETY: `buffer` is writable for `buffer.len()` bytes and `prepared.fd` is live.
            let read_bytes =
                unsafe { libc::read(prepared.fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            if read_bytes < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::WouldBlock {
                    return Err(error);
                }
            } else {
                let batch = unix_events::unix_watch_deliveries_from_inotify_bytes(
                    &buffer[..read_bytes as usize],
                    &prepared.folders,
                );
                let mut overflowed = false;
                if batch.rewatch {
                    if let Some(skip) = prepared.subfolders {
                        rewatch(&mut prepared, skip)?;
                        next_resync = prepared
                            .truncated
                            .then(|| Instant::now() + TRUNCATED_RESYNC_INTERVAL);
                    }
                } else if let Some(skip) = prepared.subfolders {
                    for rel in &batch.removed_dirs {
                        for watch in prepared.folders.remove_subtree(rel) {
                            // SAFETY: `prepared.fd` is a live inotify descriptor and `watch` came from it.
                            unsafe { libc::inotify_rm_watch(prepared.fd, watch) };
                        }
                    }
                    for rel in &batch.created_dirs {
                        if add_subdir_tree(&mut prepared, rel, skip) {
                            overflowed = true;
                            prepared.truncated = true;
                        }
                    }
                }
                for (relative, action) in batch.deliveries {
                    deliver(relative, action);
                }
                if overflowed && !batch.rewatch {
                    deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    next_resync = Some(Instant::now() + TRUNCATED_RESYNC_INTERVAL);
                }
            }
        }
        if prepared.truncated
            && next_resync.is_some_and(|at| Instant::now() >= at)
            && !cancel.is_cancelled()
        {
            deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
            next_resync = Some(Instant::now() + TRUNCATED_RESYNC_INTERVAL);
        }
    }
    Ok(())
}
