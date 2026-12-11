use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    ptr,
};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA, FileRenameInfoEx,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, SetFileInformationByHandle,
    VOLUME_NAME_DOS,
};

fn refused() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0_u16; 32 * 1024];
    // SAFETY: `file` owns a live handle and `buffer` is writable for the UTF-16 length passed.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            u32::try_from(buffer.len()).map_err(|_| refused())?,
            FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])))
}

fn open_directory(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refused());
    }
    if final_path(&file)? != path.canonicalize()? {
        return Err(refused());
    }
    Ok(file)
}

fn hold_parent(root: &Path, identity: [u8; 24], parent: &Path) -> io::Result<Vec<File>> {
    let relative = parent.strip_prefix(root).map_err(|_| refused())?;
    let root_guard = open_directory(root)?;
    let observed = crate::root_identity_file(&root_guard).map_err(|_| refused())?;
    if observed.stable_bytes() != identity {
        return Err(refused());
    }
    let mut guards = vec![root_guard];
    let mut path = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(refused());
        };
        path.push(name);
        guards.push(open_directory(&path)?);
    }
    Ok(guards)
}

fn check_target(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err(refused());
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(refused());
            }
            let mut information = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: `file` owns a live handle and `information` is a valid, writable out-pointer.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) }
                == 0
                || information.nNumberOfLinks != 1
                || final_path(&file)? != path
            {
                return Err(refused());
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn already_contains(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut file = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || final_path(&file)? != path
    {
        return Err(refused());
    }
    let mut existing = Vec::with_capacity(bytes.len().saturating_add(1));
    Read::by_ref(&mut file)
        .take(u64::try_from(bytes.len().saturating_add(1)).map_err(|_| refused())?)
        .read_to_end(&mut existing)?;
    Ok(existing == bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    Replace,
    /// Create only: a file that appeared after the last check is never replaced.
    Refuse,
}

fn rename_information(target: &Path, existing: Existing) -> io::Result<(Vec<usize>, u32)> {
    let name = target.as_os_str().encode_wide().collect::<Vec<_>>();
    let name_bytes = name
        .len()
        .checked_mul(size_of::<u16>())
        .ok_or_else(refused)?;
    let total = offset_of!(FILE_RENAME_INFO, FileName)
        .checked_add(name_bytes)
        .and_then(|length| length.checked_add(size_of::<u16>()))
        .ok_or_else(refused)?;
    // FileNameLength excludes the NUL; the Win32 request must still own it.
    let mut storage = vec![0_usize; total.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: aligned, zeroed storage holds the header, UTF-16 name and terminator.
    unsafe {
        // POSIX_SEMANTICS, plus REPLACE_IF_EXISTS when replacing: swap a
        // previously opened target name atomically without writing through its
        // old file handle. Without it the rename fails if the name exists.
        (*info).Anonymous.Flags = if existing == Existing::Replace {
            1 | 2
        } else {
            2
        };
        (*info).RootDirectory = ptr::null_mut();
        (*info).FileNameLength = u32::try_from(name_bytes).map_err(|_| refused())?;
        ptr::copy_nonoverlapping(name.as_ptr(), (*info).FileName.as_mut_ptr(), name.len());
    }
    Ok((storage, u32::try_from(total).map_err(|_| refused())?))
}

fn rename_held(source: &File, target: &Path, existing: Existing) -> io::Result<()> {
    let (mut storage, total) = rename_information(target, existing)?;
    // SAFETY: the request owns its aligned header and terminated UTF-16 name.
    unsafe {
        if SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfoEx,
            storage.as_mut_ptr().cast(),
            total,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn atomic_write(root: &Path, identity: [u8; 24], path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_checked(root, identity, path, bytes, Existing::Replace, || Ok(()))
}

/// `verify` runs after the temporary file is durable and immediately before
/// the rename, so a caller can re-check that the target is still what it
/// approved.
pub fn atomic_write_checked(
    root: &Path,
    identity: [u8; 24],
    path: &Path,
    bytes: &[u8],
    existing: Existing,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(refused)?.canonicalize()?;
    let _guards = hold_parent(root, identity, &parent)?;
    let target = parent.join(path.file_name().ok_or_else(refused)?);
    check_target(&target)?;
    if existing == Existing::Replace && already_contains(&target, bytes)? {
        return Ok(());
    }
    let temp = parent.join(format!(".sage-acp-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_DATA)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        check_target(&target)?;
        verify()?;
        rename_held(&file, &target, existing)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
