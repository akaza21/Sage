use std::{
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        raw::{c_int, c_void},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    ptr,
};

use super::super::{cancel::WatchCancel, unix_events};

const O_NONBLOCK: c_int = 0x0004;
const O_NOFOLLOW: c_int = 0x0100;
const O_DIRECTORY: c_int = 0x10_0000;
const O_CLOEXEC: c_int = 0x100_0000;
const EVFILT_VNODE: i16 = -4;
const EV_ADD: u16 = 0x0001;
const EV_CLEAR: u16 = 0x0020;
const EV_ERROR: u16 = 0x4000;
const NOTE_DELETE: u32 = 0x0000_0001;
const NOTE_WRITE: u32 = 0x0000_0002;
const NOTE_EXTEND: u32 = 0x0000_0004;
const NOTE_ATTRIB: u32 = 0x0000_0008;
const NOTE_RENAME: u32 = 0x0000_0020;
const NOTE_REVOKE: u32 = 0x0000_0040;
const WORKSPACE_MASK: u32 = NOTE_DELETE | NOTE_WRITE | NOTE_EXTEND | NOTE_ATTRIB | NOTE_RENAME;

#[repr(C)]
struct Kevent {
    ident: usize,
    filter: i16,
    flags: u16,
    fflags: u32,
    data: isize,
    udata: *mut c_void,
}

impl Kevent {
    fn empty() -> Self {
        Self {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        }
    }
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

unsafe extern "C" {
    fn kqueue() -> c_int;
    fn openat(fd: c_int, path: *const i8, flags: c_int, ...) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn kevent(
        kq: c_int,
        changelist: *const Kevent,
        nchanges: c_int,
        eventlist: *mut Kevent,
        nevents: c_int,
        timeout: *const Timespec,
    ) -> c_int;
}

pub(super) struct EditorWatch {
    kq: OwnedFd,
    parent: File,
    path: PathBuf,
    file: Option<File>,
    missing_notified: bool,
    initial_notice: Option<unix_events::UnixWatchKind>,
}

fn register(kq: &OwnedFd, file: &File) -> io::Result<()> {
    let change = Kevent {
        ident: file.as_raw_fd() as usize,
        filter: EVFILT_VNODE,
        flags: EV_ADD | EV_CLEAR,
        fflags: WORKSPACE_MASK | NOTE_REVOKE,
        ..Kevent::empty()
    };
    // SAFETY: `kq` and `file` are live descriptors and `change` is one valid kevent.
    if unsafe { kevent(kq.as_raw_fd(), &change, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn open_editor_parent(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::other("editor parent must be absolute"));
    }
    let mut directory = File::open("/")?;
    for (index, component) in path.components().enumerate() {
        if index >= 256 {
            return Err(io::Error::other("editor parent depth bound"));
        }
        let Component::Normal(name) = component else {
            if component == Component::RootDir {
                continue;
            }
            return Err(io::Error::other("editor parent component"));
        };
        let name =
            CString::new(name.as_bytes()).map_err(|_| io::Error::other("editor parent name"))?;
        // SAFETY: `directory` is a live descriptor and `name` is NUL-terminated for the call.
        let fd = unsafe {
            openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `openat` returned a new descriptor that nothing else owns.
        directory = unsafe { File::from_raw_fd(fd) };
    }
    Ok(directory)
}

pub(super) fn prepare_editor(path: &Path) -> io::Result<EditorWatch> {
    let parent_path = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "editor watch parent"))?;
    // SAFETY: `kqueue` takes no arguments and returns a new descriptor or -1.
    let fd = unsafe { kqueue() };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `kqueue` returned a new descriptor that nothing else owns.
    let kq = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: `kq` is a live descriptor and `F_SETFD` takes an integer flag argument.
    if unsafe { fcntl(kq.as_raw_fd(), 2, 1) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let parent = open_editor_parent(parent_path)?;
    register(&kq, &parent)?;
    let mut watch = EditorWatch {
        kq,
        parent,
        path: path.to_path_buf(),
        file: None,
        missing_notified: false,
        initial_notice: None,
    };
    watch.initial_notice = watch
        .reconcile_target()?
        .filter(|kind| *kind == unix_events::UnixWatchKind::Deleted);
    Ok(watch)
}

impl EditorWatch {
    fn reconcile_target(&mut self) -> io::Result<Option<unix_events::UnixWatchKind>> {
        let current = self
            .path
            .parent()
            .expect("editor parent")
            .symlink_metadata()?;
        let held = self.parent.metadata()?;
        if !current.is_dir() || current.dev() != held.dev() || current.ino() != held.ino() {
            return Err(io::Error::other("editor watch parent identity changed"));
        }
        let name = CString::new(self.path.file_name().expect("editor name").as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "editor watch name"))?;
        // SAFETY: `self.parent` is a live descriptor and `name` is NUL-terminated.
        let fd = unsafe {
            openat(
                self.parent.as_raw_fd(),
                name.as_ptr(),
                O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
            self.file = None;
            let notify = !self.missing_notified;
            self.missing_notified = true;
            return Ok(notify.then_some(unix_events::UnixWatchKind::Deleted));
        }
        // SAFETY: `openat` returned a new descriptor that nothing else owns.
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "editor watch regular file",
            ));
        }
        let same_file = self
            .file
            .as_ref()
            .map(|old| old.metadata())
            .transpose()?
            .is_some_and(|old| old.dev() == metadata.dev() && old.ino() == metadata.ino());
        if !same_file {
            self.file = None;
            register(&self.kq, &file)?;
            self.file = Some(file);
        }
        self.missing_notified = false;
        Ok(Some(unix_events::UnixWatchKind::Changed))
    }

    fn deliver_kind(
        &self,
        kind: unix_events::UnixWatchKind,
    ) -> Result<(String, u32), super::super::WorkspaceNotifyError> {
        let name = self.path.file_name().and_then(|name| name.to_str());
        unix_events::unix_watch_delivery(name, kind)
            .or_else(|_| unix_events::unix_watch_delivery(None, kind))
    }

    pub(super) fn run(
        mut self,
        cancel: &WatchCancel,
        deliver: &mut impl FnMut(String, u32),
    ) -> io::Result<()> {
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        if !cancel.is_cancelled()
            && let Some(kind) = self.initial_notice.take()
            && let Ok((relative, action)) = self.deliver_kind(kind)
        {
            deliver(relative, action);
        }
        while !cancel.is_cancelled() {
            let mut event = Kevent::empty();
            // SAFETY: `self.kq` is live and `event` and `timeout` outlive the call.
            let ready =
                unsafe { kevent(self.kq.as_raw_fd(), ptr::null(), 0, &mut event, 1, &timeout) };
            if cancel.is_cancelled() {
                break;
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if ready == 0 {
                continue;
            }
            if event.flags & EV_ERROR != 0 {
                return Err(io::Error::from_raw_os_error(event.data as c_int));
            }
            let parent_event = self.parent.as_raw_fd() as usize == event.ident;
            if parent_event && event.fflags & (NOTE_DELETE | NOTE_RENAME | NOTE_REVOKE) != 0 {
                return Err(io::Error::other("editor watch parent invalidated"));
            }
            if event.fflags & NOTE_REVOKE != 0 {
                return Err(io::Error::other("editor watch target revoked"));
            }
            let Some(kind) = self.reconcile_target()? else {
                continue;
            };
            if !cancel.is_cancelled()
                && let Ok((relative, action)) = self.deliver_kind(kind)
            {
                deliver(relative, action);
            }
        }
        Ok(())
    }
}
