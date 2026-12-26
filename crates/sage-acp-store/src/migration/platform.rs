use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};

use sage_core::error::AppResult;
use sage_core::files::{configure_no_follow, open_read_no_follow, reject_path_alias, sync_parent};

use super::{invalid, limit};

pub(super) use super::platform_anchor::{
    NativeFileIdentity, SqlitePathAnchor, anchor_existing_sqlite, create_sqlite_stage,
    delete_file_with_identity,
};

/// Held until the file closes.
pub(super) struct MigrationLock(#[expect(dead_code, reason = "the open file is the lock")] File);

impl MigrationLock {
    pub(super) fn acquire(parent: &Path) -> AppResult<Self> {
        let path = parent.join("sage.migration-v5.lock");
        reject_path_alias(&path)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        configure_no_follow(&mut options);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let file = options.open(path)?;
        if file.try_lock().is_err() {
            return invalid("another Sage process owns schema migration");
        }
        Ok(Self(file))
    }
}

pub(super) fn require_free_bytes(parent: &Path, required: u64) -> AppResult<()> {
    #[cfg(any(test, feature = "test-support"))]
    let available = {
        let _ = parent;
        super::test_failpoint::available_bytes().unwrap_or(u64::MAX)
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let available = available_bytes(parent)?;
    if available < required {
        return limit(&format!(
            "migration requires {required} free bytes but only {available} are available"
        ));
    }
    Ok(())
}

pub(super) fn sync_file(path: &Path) -> AppResult<()> {
    reject_path_alias(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    configure_no_follow(&mut options);
    options.open(path)?.sync_all()?;
    Ok(())
}

pub(super) fn rename_synced(from: &Path, to: &Path) -> AppResult<()> {
    reject_path_alias(from)?;
    reject_path_alias(to)?;
    if to.exists() {
        return invalid("migration publication target already exists");
    }
    #[cfg(unix)]
    std::fs::rename(from, to)?;
    #[cfg(windows)]
    rename_write_through(from, to)?;
    sync_parent(to)
}

pub(super) fn copy_bounded_create_new(source: &Path, target: &Path, cap: u64) -> AppResult<()> {
    let input = open_read_no_follow(source)?;
    let expected = input.metadata()?.len();
    if expected > cap {
        return limit("probe source exceeds its physical byte limit");
    }
    let mut output = create_new(target)?;
    if std::io::copy(&mut input.take(expected + 1), &mut output)? != expected {
        return invalid("probe source changed length while it was copied");
    }
    output.sync_all()?;
    drop(output);
    sync_parent(target)
}

pub(super) fn write_bounded_create_new(path: &Path, bytes: &[u8], cap: u64) -> AppResult<()> {
    if bytes.len() as u64 > cap {
        return limit("migration artifact exceeds its byte limit");
    }
    let mut file = create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    sync_parent(path)
}

fn create_new(path: &Path) -> AppResult<File> {
    reject_path_alias(path)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    configure_no_follow(&mut options);
    Ok(options.open(path)?)
}

pub(super) fn file_is_prefix_of(source: &Path, candidate: &Path, cap: u64) -> AppResult<bool> {
    let source = open_read_no_follow(source)?;
    let candidate = open_read_no_follow(candidate)?;
    let source_bytes = source.metadata()?.len();
    let length = candidate.metadata()?.len();
    if source_bytes > cap || length > source_bytes {
        return Ok(false);
    }
    let mut source = BufReader::with_capacity(1_048_576, source.take(length));
    let mut candidate = BufReader::with_capacity(1_048_576, candidate.take(length));
    loop {
        let wanted = source.fill_buf()?;
        let found = candidate.fill_buf()?;
        let common = wanted.len().min(found.len());
        if common == 0 {
            return Ok(wanted.len() == found.len());
        }
        if wanted[..common] != found[..common] {
            return Ok(false);
        }
        source.consume(common);
        candidate.consume(common);
    }
}

#[cfg(windows)]
fn rename_write_through(from: &Path, to: &Path) -> AppResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let mut from = from.as_os_str().encode_wide().collect::<Vec<_>>();
    let mut to = to.as_os_str().encode_wide().collect::<Vec<_>>();
    from.push(0);
    to.push(0);
    // SAFETY: both paths are NUL-terminated UTF-16 buffers valid for the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(all(target_os = "linux", not(any(test, feature = "test-support"))))]
fn available_bytes(path: &Path) -> AppResult<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    #[repr(C)]
    struct Statvfs {
        block_size: u64,
        fragment_size: u64,
        blocks: u64,
        blocks_free: u64,
        blocks_available: u64,
        files: u64,
        files_free: u64,
        files_available: u64,
        filesystem_id: u64,
        mount_flags: u64,
        name_max: u64,
        spare: [i32; 6],
    }
    unsafe extern "C" {
        fn statvfs(path: *const i8, output: *mut Statvfs) -> i32;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return invalid("migration directory contains a NUL byte");
    };
    let mut output = std::mem::MaybeUninit::<Statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and output points to writable storage of
    // the Linux statvfs layout for the duration of the call.
    if unsafe { statvfs(path.as_ptr(), output.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: statvfs returned success and initialized the output structure.
    let output = unsafe { output.assume_init() };
    let allocation_size = if output.fragment_size != 0 {
        output.fragment_size
    } else {
        output.block_size
    };
    Ok(output.blocks_available.saturating_mul(allocation_size))
}

#[cfg(all(windows, not(any(test, feature = "test-support"))))]
fn available_bytes(path: &Path) -> AppResult<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut path = path.as_os_str().encode_wide().collect::<Vec<_>>();
    path.push(0);
    let mut available = 0_u64;
    // SAFETY: `path` is a NUL-terminated UTF-16 buffer and `available` is a
    // valid output pointer; the optional totals are intentionally omitted.
    let result = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(available)
}

#[cfg(all(
    not(any(target_os = "linux", windows)),
    not(any(test, feature = "test-support"))
))]
fn available_bytes(_path: &Path) -> AppResult<u64> {
    invalid("migration free-space probing is not yet admitted on this platform")
}
