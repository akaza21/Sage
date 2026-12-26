#[path = "linux_poll.rs"]
mod poll;

use std::{
    collections::VecDeque,
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd},
        raw::c_int,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use poll::{
    CAP_POLL_INTERVAL, ENOSPC_RESYNC_INTERVAL, FOLDER_FLAGS, Listing, Truncation, UnwatchedTracker,
    drain_unwatched, poll_timeout_ms,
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
const READ_BUFFER_BYTES: usize = 64 * 1024;

type FolderId = (u64, u64);

pub struct Prepared {
    fd: c_int,
    root: PathBuf,
    root_id: Option<FolderId>,
    folders: unix_events::InotifyFolders,
    subfolders: Option<SkipFolder>,
    truncation: Truncation,
    unwatched: UnwatchedTracker,
}

impl Prepared {
    pub(super) fn is_incomplete(&self) -> bool {
        self.truncation != Truncation::None
    }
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
        truncation: Truncation::None,
        unwatched: UnwatchedTracker::default(),
    };
    if let Some(skip) = subfolders {
        let (folders, root_id, truncation, unwatched_roots) = watch_tree(&prepared, skip)?;
        prepared.folders = folders;
        prepared.root_id = Some(root_id);
        prepared.truncation = truncation;
        if truncation == Truncation::Cap {
            prepared.unwatched.reset(&prepared.root, unwatched_roots);
        }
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
) -> std::io::Result<(
    unix_events::InotifyFolders,
    FolderId,
    Truncation,
    Vec<String>,
)> {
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
    let mut unwatched = Vec::new();
    let truncation = walk_children(
        prepared.fd,
        skip,
        &mut folders,
        &mut queue,
        &mut examined,
        &mut unwatched,
    );
    Ok((folders, root_id, truncation, unwatched))
}

fn walk_children(
    inotify_fd: c_int,
    skip: SkipFolder,
    folders: &mut unix_events::InotifyFolders,
    queue: &mut VecDeque<(File, Option<String>)>,
    examined: &mut u64,
    unwatched: &mut Vec<String>,
) -> Truncation {
    while let Some((folder, relative)) = queue.pop_front() {
        let Some(mut listing) = Listing::open(folder) else {
            continue;
        };
        while let Some((name, kind)) = listing.next_entry() {
            *examined += 1;
            if walk_over_cap(*examined, unix_events::MAX_UNIX_WATCH_ENTRIES) {
                drain_unwatched(relative.as_deref(), queue, unwatched);
                return Truncation::Cap;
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
                let child_rel =
                    unix_events::inotify_child_relative(relative.as_deref(), name.to_bytes());
                drain_unwatched(
                    child_rel.as_deref().or(relative.as_deref()),
                    queue,
                    unwatched,
                );
                return Truncation::Cap;
            }
            match add_watch_on(inotify_fd, &child) {
                Ok(watch) => {
                    let child_relative =
                        unix_events::inotify_child_relative(relative.as_deref(), name.to_bytes());
                    folders.record(watch, child_relative.clone());
                    queue.push_back((child, child_relative));
                }
                Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => {
                    return Truncation::Enospc;
                }
                Err(_) => continue,
            }
        }
    }
    Truncation::None
}

fn add_subdir_tree(
    prepared: &mut Prepared,
    rel: &str,
    skip: SkipFolder,
) -> (Truncation, Vec<String>) {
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
        return (Truncation::None, Vec::new());
    };
    while let Some((index, seg)) = segments.next() {
        if skip(index == 0, OsStr::new(seg)) {
            return (Truncation::None, Vec::new());
        }
        let Ok(name) = CString::new(seg.as_bytes()) else {
            return (Truncation::None, Vec::new());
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
            return (Truncation::None, Vec::new());
        }
        // SAFETY: `openat` returned a newly owned file descriptor.
        current = unsafe { File::from_raw_fd(fd) };
    }
    if prepared.folders.len() >= unix_events::MAX_UNIX_WATCH_DIRECTORIES {
        return (Truncation::Cap, vec![rel.to_owned()]);
    }
    let watch = match add_watch_on(prepared.fd, &current) {
        Ok(watch) => watch,
        Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => {
            return (Truncation::Enospc, Vec::new());
        }
        Err(_) => return (Truncation::None, Vec::new()),
    };
    prepared.folders.record(watch, Some(rel.to_owned()));
    let mut queue = VecDeque::from([(current, Some(rel.to_owned()))]);
    let mut examined = 0_u64;
    let mut unwatched = Vec::new();
    let truncation = walk_children(
        prepared.fd,
        skip,
        &mut prepared.folders,
        &mut queue,
        &mut examined,
        &mut unwatched,
    );
    (truncation, unwatched)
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

fn rewatch(prepared: &mut Prepared, skip: SkipFolder) -> std::io::Result<()> {
    let (next, _, truncation, unwatched) = watch_tree(prepared, skip)?;
    for watch in prepared.folders.dropped_from(&next) {
        // SAFETY: `prepared.fd` is a live inotify descriptor and `watch` came from it.
        unsafe { libc::inotify_rm_watch(prepared.fd, watch) };
    }
    prepared.folders = next;
    prepared.truncation = truncation;
    if truncation == Truncation::Cap {
        prepared.unwatched.reset(&prepared.root, unwatched);
    } else {
        prepared.unwatched.clear();
    }
    Ok(())
}

fn schedule_timer(truncation: Truncation) -> Option<Instant> {
    match truncation {
        Truncation::None => None,
        Truncation::Cap => Some(Instant::now() + CAP_POLL_INTERVAL),
        Truncation::Enospc => Some(Instant::now() + ENOSPC_RESYNC_INTERVAL),
    }
}

fn set_incomplete(flag: &Option<Arc<AtomicBool>>, prepared: &Prepared) {
    if let Some(flag) = flag {
        flag.store(prepared.is_incomplete(), Ordering::Release);
    }
}

pub(super) fn run(
    prepared: Prepared,
    cancel: &WatchCancel,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    run_with_status(prepared, cancel, None, deliver)
}

pub(super) fn run_with_status(
    mut prepared: Prepared,
    cancel: &WatchCancel,
    incomplete: Option<Arc<AtomicBool>>,
    deliver: &mut impl FnMut(String, u32),
) -> std::io::Result<()> {
    set_incomplete(&incomplete, &prepared);
    let mut next_resync = schedule_timer(prepared.truncation);
    if prepared.truncation == Truncation::Enospc && !cancel.is_cancelled() {
        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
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
                let mut enospc_hit = false;
                if batch.rewatch {
                    if let Some(skip) = prepared.subfolders {
                        rewatch(&mut prepared, skip)?;
                        set_incomplete(&incomplete, &prepared);
                        next_resync = schedule_timer(prepared.truncation);
                    }
                } else if let Some(skip) = prepared.subfolders {
                    for rel in &batch.removed_dirs {
                        for watch in prepared.folders.remove_subtree(rel) {
                            // SAFETY: `prepared.fd` is a live inotify descriptor and `watch` came from it.
                            unsafe { libc::inotify_rm_watch(prepared.fd, watch) };
                        }
                    }
                    for rel in &batch.created_dirs {
                        let (truncation, unwatched) = add_subdir_tree(&mut prepared, rel, skip);
                        match truncation {
                            Truncation::Enospc => {
                                enospc_hit = true;
                                prepared.truncation = Truncation::Enospc;
                            }
                            Truncation::Cap if prepared.truncation != Truncation::Enospc => {
                                prepared.truncation = Truncation::Cap;
                                prepared.unwatched.reset(&prepared.root, unwatched);
                            }
                            _ => {}
                        }
                    }
                    set_incomplete(&incomplete, &prepared);
                    if prepared.truncation != Truncation::None && next_resync.is_none() {
                        next_resync = schedule_timer(prepared.truncation);
                    }
                }
                for (relative, action) in batch.deliveries {
                    deliver(relative, action);
                }
                if enospc_hit && !batch.rewatch {
                    deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    next_resync = schedule_timer(Truncation::Enospc);
                }
            }
        }
        if next_resync.is_some_and(|at| Instant::now() >= at) && !cancel.is_cancelled() {
            match prepared.truncation {
                Truncation::Enospc => {
                    if let Some(skip) = prepared.subfolders {
                        rewatch(&mut prepared, skip)?;
                        set_incomplete(&incomplete, &prepared);
                    }
                    deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    next_resync = schedule_timer(prepared.truncation);
                }
                Truncation::Cap => {
                    if prepared.unwatched.poll_changed(&prepared.root) {
                        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    }
                    next_resync = schedule_timer(Truncation::Cap);
                }
                Truncation::None => next_resync = None,
            }
        }
    }
    Ok(())
}
