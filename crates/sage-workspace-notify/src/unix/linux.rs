#[path = "linux_ignore.rs"]
mod ignore_filter;
#[path = "linux_poll.rs"]
mod poll;

use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::{File, OpenOptions},
    os::{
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

use ignore_filter::{
    DirWatchMode, WatchIgnoreFilter, apply_dir_events, is_gitignore_relative,
    reload_filter_and_exclude_watch,
};
use poll::{
    ENOSPC_RESYNC_INTERVAL, FOLDER_FLAGS, Listing, Truncation, UnwatchedTracker, add_path_watch,
    add_watch_on, close_fd, drain_unwatched, next_enospc_interval, open_inotify_fd, open_subdir,
    poll_ready, read_inotify, rm_watch, schedule_timer,
};
use sage_workspace::{file_walk::walk_over_cap, ignore_rules::FolderChain};

use super::super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, cancel::WatchCancel, unix_events,
};
use unix_events::SkipFolder;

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
    ignore_filter: Option<WatchIgnoreFilter>,
    exclude_watch: Option<c_int>,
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
        close_fd(self.fd);
    }
}

pub(super) fn prepare(root: &Path, subfolders: Option<SkipFolder>) -> std::io::Result<Prepared> {
    let fd = open_inotify_fd()?;
    let mut prepared = Prepared {
        fd,
        root: root.to_path_buf(),
        root_id: None,
        folders: unix_events::InotifyFolders::new(subfolders.is_some()),
        subfolders,
        ignore_filter: None,
        exclude_watch: None,
        truncation: Truncation::None,
        unwatched: UnwatchedTracker::default(),
    };
    if let Some(skip) = subfolders {
        if std::ptr::fn_addr_eq(skip, unix_events::skip_checkout_folder as SkipFolder) {
            prepared.ignore_filter = Some(reload_filter_and_exclude_watch(
                &prepared.root,
                prepared.fd,
                &mut prepared.exclude_watch,
                IN_TREE_MASK,
            ));
        }
        let (folders, root_id, truncation, unwatched_roots) = watch_tree(&prepared, skip)?;
        prepared.folders = folders;
        prepared.root_id = Some(root_id);
        prepared.truncation = truncation;
        if matches!(truncation, Truncation::Cap | Truncation::Enospc) {
            prepared.unwatched.reset(&prepared.root, unwatched_roots);
        }
        return Ok(prepared);
    }
    let watch = add_path_watch(fd, &prepared.root, IN_WATCH_MASK)?;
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
    folders.record(
        add_watch_on(prepared.fd, &root, IN_TREE_MASK)?,
        Some(String::new()),
    );
    let root_chain = prepared
        .ignore_filter
        .as_ref()
        .map(WatchIgnoreFilter::root_chain)
        .unwrap_or_default();
    let mut queue = VecDeque::from([(root, Some(String::new()), (root_chain, false))]);
    let mut examined = 0_u64;
    let mut unwatched = Vec::new();
    let truncation = walk_children(
        prepared.fd,
        skip,
        prepared.ignore_filter.as_ref(),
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
    ignore_filter: Option<&WatchIgnoreFilter>,
    folders: &mut unix_events::InotifyFolders,
    queue: &mut VecDeque<(File, Option<String>, (FolderChain, bool))>,
    examined: &mut u64,
    unwatched: &mut Vec<String>,
) -> Truncation {
    while let Some((folder, relative, (chain, inside_ignored))) = queue.pop_front() {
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
            let child_relative =
                unix_events::inotify_child_relative(relative.as_deref(), name.to_bytes());
            let (skip_child, shallow_only, child_inside_ignored) =
                match (ignore_filter, child_relative.as_deref()) {
                    (Some(filter), Some(rel)) => {
                        filter.child_watch_decision(&chain, inside_ignored, rel)
                    }
                    _ => (false, false, false),
                };
            if skip_child {
                continue;
            }
            let Some(child) = listing.open_folder(&name) else {
                continue;
            };
            if folders.len() >= unix_events::MAX_UNIX_WATCH_DIRECTORIES {
                drain_unwatched(relative.as_deref(), queue, unwatched);
                return Truncation::Cap;
            }
            match add_watch_on(inotify_fd, &child, IN_TREE_MASK) {
                Ok(watch) => {
                    folders.record(watch, child_relative.clone());
                    if !shallow_only {
                        let child_chain = match (ignore_filter, child_relative.as_deref()) {
                            (Some(filter), Some(rel)) => filter.enter_dir(&chain, rel),
                            _ => FolderChain::default(),
                        };
                        queue.push_back((
                            child,
                            child_relative,
                            (child_chain, child_inside_ignored),
                        ));
                    }
                }
                Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => {
                    drain_unwatched(relative.as_deref(), queue, unwatched);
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
    let mode = match &prepared.ignore_filter {
        Some(filter) => filter.dir_watch_mode(rel),
        None => DirWatchMode::Recursive(FolderChain::default(), false),
    };
    let (shallow_only, chain, inside_ignored) = match mode {
        DirWatchMode::Skip => return (Truncation::None, Vec::new()),
        DirWatchMode::Shallow => (true, FolderChain::default(), false),
        DirWatchMode::Recursive(chain, inside) => (false, chain, inside),
    };
    let Some(current) = open_subdir(&prepared.root, rel, skip) else {
        return (Truncation::None, Vec::new());
    };
    if prepared.folders.len() >= unix_events::MAX_UNIX_WATCH_DIRECTORIES {
        return (Truncation::Cap, vec![rel.to_owned()]);
    }
    let watch = match add_watch_on(prepared.fd, &current, IN_TREE_MASK) {
        Ok(watch) => watch,
        Err(err) if err.raw_os_error() == Some(libc::ENOSPC) => {
            return (Truncation::Enospc, vec![rel.to_owned()]);
        }
        Err(_) => return (Truncation::None, Vec::new()),
    };
    prepared.folders.record(watch, Some(rel.to_owned()));
    if shallow_only {
        return (Truncation::None, Vec::new());
    }
    let mut queue = VecDeque::from([(current, Some(rel.to_owned()), (chain, inside_ignored))]);
    let mut examined = 0_u64;
    let mut unwatched = Vec::new();
    let truncation = walk_children(
        prepared.fd,
        skip,
        prepared.ignore_filter.as_ref(),
        &mut prepared.folders,
        &mut queue,
        &mut examined,
        &mut unwatched,
    );
    (truncation, unwatched)
}

fn rewatch(prepared: &mut Prepared, skip: SkipFolder) -> std::io::Result<()> {
    if prepared.ignore_filter.is_some() {
        prepared.ignore_filter = Some(reload_filter_and_exclude_watch(
            &prepared.root,
            prepared.fd,
            &mut prepared.exclude_watch,
            IN_TREE_MASK,
        ));
    }
    let (next, _, truncation, unwatched) = watch_tree(prepared, skip)?;
    for watch in prepared.folders.dropped_from(&next) {
        rm_watch(prepared.fd, watch);
    }
    prepared.folders = next;
    prepared.truncation = truncation;
    if matches!(truncation, Truncation::Cap | Truncation::Enospc) {
        prepared.unwatched.sync_roots(&prepared.root, unwatched);
    } else {
        prepared.unwatched.clear();
    }
    Ok(())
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
    let mut enospc_interval = ENOSPC_RESYNC_INTERVAL;
    let mut next_resync = schedule_timer(prepared.truncation, enospc_interval);
    if prepared.truncation == Truncation::Enospc && !cancel.is_cancelled() {
        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
    }
    let mut buffer = vec![0_u8; READ_BUFFER_BYTES];
    while !cancel.is_cancelled() {
        let readable = match poll_ready(prepared.fd, cancel.event_fd(), next_resync) {
            Ok(readable) => readable,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if cancel.is_cancelled() {
            break;
        }
        if readable {
            match read_inotify(prepared.fd, &mut buffer) {
                Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => return Err(error),
                Err(_) => {}
                Ok(read_bytes) => {
                    let batch = unix_events::unix_watch_deliveries_from_inotify_bytes(
                        &buffer[..read_bytes],
                        &prepared.folders,
                    );
                    let mut enospc_hit = false;
                    let gitignore_changed = prepared.ignore_filter.is_some()
                        && batch
                            .deliveries
                            .iter()
                            .any(|(rel, _)| is_gitignore_relative(rel));
                    let exclude_changed = prepared.exclude_watch.is_some_and(|wd| {
                        unix_events::inotify_bytes_touched_watch_file(
                            &buffer[..read_bytes],
                            wd,
                            b"exclude",
                        )
                    });
                    if batch.rewatch || gitignore_changed || exclude_changed {
                        if let Some(skip) = prepared.subfolders {
                            rewatch(&mut prepared, skip)?;
                            set_incomplete(&incomplete, &prepared);
                            if prepared.truncation != Truncation::Enospc {
                                enospc_interval = ENOSPC_RESYNC_INTERVAL;
                            }
                            next_resync = schedule_timer(prepared.truncation, enospc_interval);
                        }
                    } else if let Some(skip) = prepared.subfolders {
                        enospc_hit = apply_dir_events(&mut prepared, &batch, skip);
                        set_incomplete(&incomplete, &prepared);
                        if prepared.truncation != Truncation::None && next_resync.is_none() {
                            next_resync = schedule_timer(prepared.truncation, enospc_interval);
                        }
                    }
                    for (relative, action) in batch.deliveries {
                        deliver(relative, action);
                    }
                    if enospc_hit && !batch.rewatch && !gitignore_changed && !exclude_changed {
                        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                        next_resync = schedule_timer(Truncation::Enospc, enospc_interval);
                    }
                }
            }
        }
        if next_resync.is_some_and(|at| Instant::now() >= at) && !cancel.is_cancelled() {
            match prepared.truncation {
                Truncation::Enospc => {
                    let prev_watches = prepared.folders.len();
                    let polled_change = prepared.unwatched.poll_changed(&prepared.root);
                    if let Some(skip) = prepared.subfolders {
                        rewatch(&mut prepared, skip)?;
                        set_incomplete(&incomplete, &prepared);
                    }
                    if prepared.truncation == Truncation::Enospc {
                        enospc_interval = next_enospc_interval(enospc_interval);
                    } else {
                        enospc_interval = ENOSPC_RESYNC_INTERVAL;
                    }
                    if polled_change
                        || prepared.truncation != Truncation::Enospc
                        || prepared.folders.len() != prev_watches
                    {
                        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    }
                    next_resync = schedule_timer(prepared.truncation, enospc_interval);
                }
                Truncation::Cap => {
                    if prepared.unwatched.poll_changed(&prepared.root) {
                        deliver(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                    }
                    next_resync = schedule_timer(Truncation::Cap, enospc_interval);
                }
                Truncation::None => next_resync = None,
            }
        }
    }
    Ok(())
}
