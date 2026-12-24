use std::{
    fs::{File, OpenOptions},
    mem::{offset_of, size_of},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path},
    ptr,
};

use sage_core::error::{AppError, AppResult};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo, SetFileInformationByHandle,
};

use crate::root_identity_file;

use super::ParentAuthority;

fn open_directory(path: &Path) -> AppResult<File> {
    let directory = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(AppError::InvalidRequest(
            "file rename parent traverses a reparse point".into(),
        ));
    }
    Ok(directory)
}

pub(crate) fn open_parent(authority: ParentAuthority<'_>) -> AppResult<Vec<File>> {
    let root = open_directory(authority.root)?;
    if root_identity_file(&root)? != authority.expected_root {
        return Err(AppError::InvalidRequest(
            "workspace root identity changed before file rename".into(),
        ));
    }
    let mut directories = vec![root];
    let mut path = authority.root.to_path_buf();
    for component in Path::new(authority.relative_path).components() {
        let Component::Normal(name) = component else {
            return Err(AppError::InvalidRequest(
                "file rename parent is not canonical".into(),
            ));
        };
        path.push(name);
        directories.push(open_directory(&path)?);
    }
    Ok(directories)
}

fn open_source(path: &Path, allows_folder: bool) -> AppResult<File> {
    let source = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = source.metadata()?;
    let is_allowed = metadata.is_file() || allows_folder && metadata.is_dir();
    if !is_allowed || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(AppError::InvalidRequest(
            "only a regular file or folder can be renamed, and only a file can be moved".into(),
        ));
    }
    Ok(source)
}

fn rename_information(target: &Path) -> AppResult<(Vec<usize>, u32)> {
    use std::os::windows::ffi::OsStrExt;

    let name = target.as_os_str().encode_wide().collect::<Vec<_>>();
    let name_bytes = name
        .len()
        .checked_mul(size_of::<u16>())
        .ok_or_else(|| AppError::ResourceLimit("file rename name is too large".into()))?;
    let total = offset_of!(FILE_RENAME_INFO, FileName)
        .checked_add(name_bytes)
        .and_then(|length| length.checked_add(size_of::<u16>()))
        .ok_or_else(|| AppError::ResourceLimit("file rename request is too large".into()))?;
    // FileNameLength excludes the NUL; the Win32 request must still own it.
    let mut storage = vec![0_usize; total.div_ceil(size_of::<usize>())];
    let information = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: aligned, zeroed storage holds the header, UTF-16 name and terminator.
    unsafe {
        (*information).Anonymous.ReplaceIfExists = false;
        (*information).RootDirectory = std::ptr::null_mut();
        (*information).FileNameLength = u32::try_from(name_bytes)
            .map_err(|_| AppError::ResourceLimit("file rename name is too large".into()))?;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            (*information).FileName.as_mut_ptr(),
            name.len(),
        );
    }
    let total = u32::try_from(total)
        .map_err(|_| AppError::ResourceLimit("file rename request is too large".into()))?;
    Ok((storage, total))
}

fn rename_held(source: &File, target: &Path) -> AppResult<()> {
    let (mut storage, total) = rename_information(target)?;
    // SAFETY: the request owns its aligned header and terminated UTF-16 name.
    unsafe {
        if SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfo,
            storage.as_mut_ptr().cast(),
            total,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

fn parent_path(root: &Path, parent_relative: &str) -> std::path::PathBuf {
    if parent_relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(parent_relative)
    }
}

pub(in crate::file_rename) fn rename_noreplace(
    from: ParentAuthority<'_>,
    to: ParentAuthority<'_>,
    (old, new): (&str, &str),
    allows_folder: bool,
) -> AppResult<()> {
    let source_path = parent_path(from.root, from.relative_path).join(old);
    let target_path = parent_path(to.root, to.relative_path).join(new);
    let _held_folders = (open_parent(from)?, open_parent(to)?);
    rename_held(&open_source(&source_path, allows_folder)?, &target_path)
}

#[cfg(test)]
mod buffer_tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    #[test]
    fn rename_information_terminates_every_utf16_alignment() {
        for suffix in ["", "a", "ab", "abc"] {
            let path = std::path::PathBuf::from(format!(r"C:\fixture\lock-🔒{suffix}.txt"));
            let expected = path.as_os_str().encode_wide().collect::<Vec<_>>();
            let (storage, length) = rename_information(&path).unwrap();
            let end = offset_of!(FILE_RENAME_INFO, FileName) + expected.len() * 2;
            assert!(
                length as usize >= end + 2,
                "request must include its terminator"
            );
            assert!(storage.len() * size_of::<usize>() >= length as usize);
            // SAFETY: the builder owns the header and the bounds above include the terminator.
            unsafe {
                let info = storage.as_ptr().cast::<FILE_RENAME_INFO>();
                assert_eq!((*info).FileNameLength as usize, expected.len() * 2);
                let name =
                    std::slice::from_raw_parts((*info).FileName.as_ptr(), expected.len() + 1);
                assert_eq!(&name[..expected.len()], expected);
                assert_eq!(name[expected.len()], 0);
            }
        }
    }

    #[test]
    fn held_rename_reaches_the_exact_target_for_every_alignment() {
        let root = std::env::temp_dir().join(format!("sage-rename-nul-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        for suffix in ["", "a", "ab", "abc"] {
            let before = root.join("before.txt");
            let after = root.join(format!("after{suffix}.txt"));
            std::fs::write(&before, b"retained").unwrap();
            let source = open_source(&before, false).unwrap();
            rename_held(&source, &after).unwrap();
            assert!(!before.exists());
            assert_eq!(std::fs::read(&after).unwrap(), b"retained");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
