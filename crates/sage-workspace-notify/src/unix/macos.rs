use std::{
    ffi::CStr,
    io,
    os::raw::{c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    ptr,
};

use super::super::{
    OVERFLOW_NOTIFY_ACTION, OVERFLOW_RELATIVE_PATH, cancel::WatchCancel, relative_from_notify_name,
    unix_events,
};
use super::macos_editor::{EditorWatch, prepare_editor as prepare_editor_watch};

type CFIndex = isize;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFRunLoopRef = *const c_void;
type CFRunLoopMode = CFStringRef;
type CFTimeInterval = f64;
type FSEventStreamRef = *mut c_void;
type ConstFSEventStreamRef = *const c_void;
type FSEventStreamEventId = u64;
type FSEventStreamCreateFlags = u32;
type FSEventStreamEventFlags = u32;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW: u64 = 0xFFFF_FFFF_FFFF_FFFF;
const K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER: u32 = 0x0000_0002;
const K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS: u32 = 0x0000_0010;

const K_FSEVENT_STREAM_EVENT_FLAG_MUST_SCAN_SUB_DIRS: u32 = 0x0000_0001;
const K_FSEVENT_STREAM_EVENT_FLAG_USER_DROPPED: u32 = 0x0000_0002;
const K_FSEVENT_STREAM_EVENT_FLAG_KERNEL_DROPPED: u32 = 0x0000_0004;
const K_FSEVENT_STREAM_EVENT_FLAG_HISTORY_DONE: u32 = 0x0000_0010;
const K_FSEVENT_STREAM_EVENT_FLAG_ROOT_CHANGED: u32 = 0x0000_0020;
const K_FSEVENT_STREAM_EVENT_FLAG_MOUNT: u32 = 0x0000_0040;
const K_FSEVENT_STREAM_EVENT_FLAG_UNMOUNT: u32 = 0x0000_0080;
const K_FSEVENT_STREAM_EVENT_FLAG_ITEM_CREATED: u32 = 0x0000_0100;
const K_FSEVENT_STREAM_EVENT_FLAG_ITEM_REMOVED: u32 = 0x0000_0200;
const K_FSEVENT_STREAM_EVENT_FLAG_ITEM_RENAMED: u32 = 0x0000_0800;

const OVERFLOW_FLAGS: u32 = K_FSEVENT_STREAM_EVENT_FLAG_MUST_SCAN_SUB_DIRS
    | K_FSEVENT_STREAM_EVENT_FLAG_USER_DROPPED
    | K_FSEVENT_STREAM_EVENT_FLAG_KERNEL_DROPPED
    | K_FSEVENT_STREAM_EVENT_FLAG_ROOT_CHANGED
    | K_FSEVENT_STREAM_EVENT_FLAG_MOUNT
    | K_FSEVENT_STREAM_EVENT_FLAG_UNMOUNT;

#[repr(C)]
struct FSEventStreamContext {
    version: CFIndex,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(info: *const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(info: *const c_void)>,
    copy_description: Option<unsafe extern "C" fn(info: *const c_void) -> CFStringRef>,
}

type FSEventStreamCallback = unsafe extern "C" fn(
    stream_ref: ConstFSEventStreamRef,
    client_callback_info: *mut c_void,
    num_events: usize,
    event_paths: *mut c_void,
    event_flags: *const FSEventStreamEventFlags,
    event_ids: *const FSEventStreamEventId,
);

type CFRunLoopSourceRef = *const c_void;

#[repr(C)]
struct CFRunLoopSourceContext {
    version: CFIndex,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(info: *const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(info: *const c_void)>,
    copy_description: Option<unsafe extern "C" fn(info: *const c_void) -> CFStringRef>,
    equal: Option<unsafe extern "C" fn(info1: *const c_void, info2: *const c_void) -> u8>,
    hash: Option<unsafe extern "C" fn(info: *const c_void) -> usize>,
    schedule:
        Option<unsafe extern "C" fn(info: *mut c_void, rl: CFRunLoopRef, mode: CFRunLoopMode)>,
    cancel: Option<unsafe extern "C" fn(info: *mut c_void, rl: CFRunLoopRef, mode: CFRunLoopMode)>,
    perform: Option<unsafe extern "C" fn(info: *mut c_void)>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: u8;
    static kCFRunLoopDefaultMode: CFStringRef;
    fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_rep: u8,
    ) -> CFStringRef;
    fn CFArrayCreate(
        alloc: CFAllocatorRef,
        values: *const *const c_void,
        num_values: CFIndex,
        call_backs: *const c_void,
    ) -> CFArrayRef;
    fn CFRelease(cf: *const c_void);
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    fn CFRunLoopSourceCreate(
        allocator: CFAllocatorRef,
        order: CFIndex,
        context: *mut CFRunLoopSourceContext,
    ) -> CFRunLoopSourceRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFRunLoopMode);
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFRunLoopMode);
}

unsafe extern "C" fn cancel_source_perform(_info: *mut c_void) {
    // SAFETY: Called on the run loop thread when `WatchCancel::cancel()` signals the source.
    unsafe {
        CFRunLoopStop(CFRunLoopGetCurrent());
    }
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: CFAllocatorRef,
        callback: FSEventStreamCallback,
        context: *mut FSEventStreamContext,
        paths_to_watch: CFArrayRef,
        since_when: FSEventStreamEventId,
        latency: CFTimeInterval,
        flags: FSEventStreamCreateFlags,
    ) -> FSEventStreamRef;
    fn FSEventStreamScheduleWithRunLoop(
        stream_ref: FSEventStreamRef,
        run_loop: CFRunLoopRef,
        run_loop_mode: CFRunLoopMode,
    );
    fn FSEventStreamStart(stream_ref: FSEventStreamRef) -> u8;
    fn FSEventStreamStop(stream_ref: FSEventStreamRef);
    fn FSEventStreamInvalidate(stream_ref: FSEventStreamRef);
    fn FSEventStreamRelease(stream_ref: FSEventStreamRef);
}

enum PreparedKind {
    FsEvents(PathBuf),
    Editor(EditorWatch),
}

pub struct Prepared(PreparedKind);

pub(super) fn prepare(root: &Path) -> io::Result<Prepared> {
    let canonical = root.canonicalize()?;
    if !canonical.is_dir() {
        return Err(io::Error::other("notify root must be a directory"));
    }
    Ok(Prepared(PreparedKind::FsEvents(canonical)))
}

pub(super) fn prepare_editor(path: &Path) -> io::Result<Prepared> {
    prepare_editor_watch(path).map(|editor| Prepared(PreparedKind::Editor(editor)))
}

struct CallbackState<'a> {
    root: &'a Path,
    cancel: &'a WatchCancel,
    deliver: &'a mut dyn FnMut(String, u32),
}

unsafe extern "C" fn fsevents_callback(
    _stream_ref: ConstFSEventStreamRef,
    client_callback_info: *mut c_void,
    num_events: usize,
    event_paths: *mut c_void,
    event_flags: *const FSEventStreamEventFlags,
    _event_ids: *const FSEventStreamEventId,
) {
    if client_callback_info.is_null() || event_paths.is_null() || event_flags.is_null() {
        return;
    }
    // SAFETY: `client_callback_info` points to the live `CallbackState` on `run`'s stack
    // for the duration of `CFRunLoopRun()`, and `FSEvents` invokes this callback on that thread.
    let state = unsafe { &mut *client_callback_info.cast::<CallbackState<'_>>() };
    if state.cancel.is_cancelled() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Without `kFSEventStreamCreateFlagUseCFTypes`, FSEvents passes `num_events`
        // NUL-terminated UTF-8 C strings and `num_events` flags.
        let paths =
            unsafe { std::slice::from_raw_parts(event_paths.cast::<*const c_char>(), num_events) };
        // SAFETY: `event_flags` holds `num_events` entries matching `paths`.
        let flags = unsafe { std::slice::from_raw_parts(event_flags, num_events) };
        for (&raw_path, &flag) in paths.iter().zip(flags.iter()) {
            if state.cancel.is_cancelled() {
                break;
            }
            if flag & K_FSEVENT_STREAM_EVENT_FLAG_HISTORY_DONE != 0 {
                continue;
            }
            if flag & OVERFLOW_FLAGS != 0 {
                (state.deliver)(OVERFLOW_RELATIVE_PATH.to_string(), OVERFLOW_NOTIFY_ACTION);
                continue;
            }
            if raw_path.is_null() {
                continue;
            }
            // SAFETY: `raw_path` is a non-null NUL-terminated C string from FSEvents.
            let Ok(path_str) = unsafe { CStr::from_ptr(raw_path) }.to_str() else {
                continue;
            };
            let abs = Path::new(path_str);
            let Ok(rel_path) = abs.strip_prefix(state.root) else {
                continue;
            };
            let Some(rel_str) = rel_path.to_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Ok(relative) = relative_from_notify_name(rel_str) else {
                continue;
            };
            let kind = event_kind_for_flags(flag, abs);
            if let Ok((_, action)) = unix_events::unix_watch_delivery(Some(&relative), kind) {
                (state.deliver)(relative, action);
            }
        }
    }));
}

fn event_kind_for_flags(flag: u32, path: &Path) -> unix_events::UnixWatchKind {
    if flag & K_FSEVENT_STREAM_EVENT_FLAG_ITEM_REMOVED != 0 {
        unix_events::UnixWatchKind::Deleted
    } else if flag & K_FSEVENT_STREAM_EVENT_FLAG_ITEM_CREATED != 0 {
        unix_events::UnixWatchKind::Created
    } else if flag & K_FSEVENT_STREAM_EVENT_FLAG_ITEM_RENAMED != 0 {
        if path.symlink_metadata().is_ok() {
            unix_events::UnixWatchKind::RenamedNew
        } else {
            unix_events::UnixWatchKind::RenamedOld
        }
    } else {
        unix_events::UnixWatchKind::Changed
    }
}

pub(super) fn run(
    prepared: Prepared,
    cancel: &WatchCancel,
    deliver: &mut impl FnMut(String, u32),
) -> io::Result<()> {
    run_with_armed(prepared, cancel, || {}, deliver)
}

pub(super) fn run_with_armed(
    prepared: Prepared,
    cancel: &WatchCancel,
    on_armed: impl FnOnce(),
    deliver: &mut impl FnMut(String, u32),
) -> io::Result<()> {
    let root = match prepared.0 {
        PreparedKind::Editor(editor) => {
            on_armed();
            return editor.run(cancel, deliver);
        }
        PreparedKind::FsEvents(root) => root,
    };
    if cancel.is_cancelled() {
        return Ok(());
    }
    let root_bytes = root.as_os_str().as_encoded_bytes();
    // SAFETY: `root_bytes` points to valid UTF-8 bytes of `root`.
    let cf_path = unsafe {
        CFStringCreateWithBytes(
            ptr::null(),
            root_bytes.as_ptr(),
            root_bytes.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    if cf_path.is_null() {
        return Err(io::Error::other("CFStringCreateWithBytes failed"));
    }
    let values = [cf_path];
    // SAFETY: `values` holds 1 valid `CFStringRef` and `kCFTypeArrayCallBacks` is valid.
    let cf_paths = unsafe {
        CFArrayCreate(
            ptr::null(),
            values.as_ptr(),
            1,
            (&raw const kCFTypeArrayCallBacks).cast::<c_void>(),
        )
    };
    // SAFETY: `cf_paths` retained `cf_path` (or failed), so we release our ref here.
    unsafe { CFRelease(cf_path) };
    if cf_paths.is_null() {
        return Err(io::Error::other("CFArrayCreate failed"));
    }

    let mut source_ctx = CFRunLoopSourceContext {
        version: 0,
        info: ptr::null_mut(),
        retain: None,
        release: None,
        copy_description: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(cancel_source_perform),
    };
    // SAFETY: `source_ctx` is initialized with `version = 0` and a valid perform callback.
    let cancel_source = unsafe { CFRunLoopSourceCreate(ptr::null(), 0, &raw mut source_ctx) };
    if cancel_source.is_null() {
        // SAFETY: `cf_paths` is a valid CFArrayRef owned here.
        unsafe { CFRelease(cf_paths) };
        return Err(io::Error::other("CFRunLoopSourceCreate failed"));
    }

    // SAFETY: `CFRunLoopGetCurrent` returns the current thread's non-null run loop.
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    // SAFETY: `run_loop`, `cancel_source`, and `kCFRunLoopDefaultMode` are live CF objects.
    unsafe { CFRunLoopAddSource(run_loop, cancel_source, kCFRunLoopDefaultMode) };
    if !cancel.register_run_loop(run_loop, cancel_source) {
        // SAFETY: Clean up owned CF objects before early return.
        unsafe {
            CFRunLoopRemoveSource(run_loop, cancel_source, kCFRunLoopDefaultMode);
            CFRelease(cancel_source);
            CFRelease(cf_paths);
        }
        return Ok(());
    }

    let mut state = CallbackState {
        root: &root,
        cancel,
        deliver,
    };
    let mut context = FSEventStreamContext {
        version: 0,
        info: (&raw mut state).cast::<c_void>(),
        retain: None,
        release: None,
        copy_description: None,
    };
    // SAFETY: `context` and `cf_paths` are valid; the stream is stopped, invalidated,
    // and released before `state` and `run_loop` leave scope.
    let stream = unsafe {
        FSEventStreamCreate(
            ptr::null(),
            fsevents_callback,
            &raw mut context,
            cf_paths,
            K_FSEVENT_STREAM_EVENT_ID_SINCE_NOW,
            0.1,
            K_FSEVENT_STREAM_CREATE_FLAG_FILE_EVENTS | K_FSEVENT_STREAM_CREATE_FLAG_NO_DEFER,
        )
    };
    // SAFETY: `FSEventStreamCreate` retained what it needed from `cf_paths`.
    unsafe { CFRelease(cf_paths) };
    if stream.is_null() {
        cancel.unregister_run_loop(run_loop);
        // SAFETY: Clean up `cancel_source` owned by this frame.
        unsafe {
            CFRunLoopRemoveSource(run_loop, cancel_source, kCFRunLoopDefaultMode);
            CFRelease(cancel_source);
        }
        return Err(io::Error::other("FSEventStreamCreate failed"));
    }

    // SAFETY: `stream`, `run_loop`, and `kCFRunLoopDefaultMode` are valid live CoreFoundation objects.
    unsafe {
        FSEventStreamScheduleWithRunLoop(stream, run_loop, kCFRunLoopDefaultMode);
    }
    // SAFETY: `stream` is scheduled on `run_loop`.
    let started = unsafe { FSEventStreamStart(stream) };
    if started == 0 {
        // SAFETY: `stream` was created and scheduled; clean up completely on failure.
        unsafe {
            FSEventStreamInvalidate(stream);
            FSEventStreamRelease(stream);
            CFRunLoopRemoveSource(run_loop, cancel_source, kCFRunLoopDefaultMode);
            CFRelease(cancel_source);
        }
        cancel.unregister_run_loop(run_loop);
        return Err(io::Error::other("FSEventStreamStart failed"));
    }
    on_armed();

    if !cancel.is_cancelled() {
        // SAFETY: `run_loop` has `stream` and `cancel_source` scheduled.
        unsafe { CFRunLoopRun() };
    }

    // SAFETY: Stop, invalidate, and release `stream` and `cancel_source` before `state` drops.
    unsafe {
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
        CFRunLoopRemoveSource(run_loop, cancel_source, kCFRunLoopDefaultMode);
        CFRelease(cancel_source);
    }
    cancel.unregister_run_loop(run_loop);
    Ok(())
}
