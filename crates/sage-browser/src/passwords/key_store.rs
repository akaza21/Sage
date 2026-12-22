use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use zeroize::Zeroizing;

use super::{VaultError, VaultResult, cipher::VaultKey, file_identity::FileIdentity};

#[cfg(windows)]
pub(crate) mod dpapi;

const MAX_WRAPPED_KEY_BYTES: u64 = 4 * 1024;

pub(crate) trait KeyProtector: Send + Sync {
    fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>>;
    fn unprotect(&self, wrapped: &[u8]) -> VaultResult<Zeroizing<Vec<u8>>>;
}

pub(crate) fn platform_protector() -> Option<Arc<dyn KeyProtector>> {
    #[cfg(windows)]
    {
        Some(Arc::new(dpapi::Dpapi))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) struct LoadedKey {
    key: VaultKey,
    file: FileIdentity,
}

impl LoadedKey {
    pub(crate) fn key(&self) -> &VaultKey {
        &self.key
    }
}

pub(crate) struct KeyFile {
    path: PathBuf,
    protector: Arc<dyn KeyProtector>,
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn reject_if_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "vault key path must not be a symbolic link",
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn configure_no_follow(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
}

fn open_staging_new(staging: &Path) -> io::Result<fs::File> {
    match fs::symlink_metadata(staging) {
        Ok(meta) if is_symlink_or_reparse(&meta) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "vault key staging path must not be a symbolic link",
            ));
        }
        Ok(meta) if meta.is_file() => fs::remove_file(staging)?,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "vault key staging path must be a regular file",
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    configure_no_follow(&mut options);
    options.open(staging)
}

impl KeyFile {
    pub(crate) fn new(path: PathBuf, protector: Arc<dyn KeyProtector>) -> Self {
        Self { path, protector }
    }

    pub(crate) fn load(&self) -> VaultResult<Option<LoadedKey>> {
        let Some(file) = self.open()? else {
            return Ok(None);
        };
        let identity = FileIdentity::of(&file)?;
        let wrapped = sage_core::bounded_read::read_capped(file, MAX_WRAPPED_KEY_BYTES)?
            .ok_or(VaultError::KeyLost)?;
        let key = self.protector.unprotect(&wrapped)?;
        let key = VaultKey::from_bytes(&key).ok_or(VaultError::KeyLost)?;
        Ok(Some(LoadedKey {
            key,
            file: identity,
        }))
    }

    pub(crate) fn still_holds(&self, loaded: &LoadedKey) -> VaultResult<bool> {
        Ok(match self.open()? {
            Some(file) => FileIdentity::of(&file)? == loaded.file,
            None => false,
        })
    }

    fn open(&self) -> VaultResult<Option<fs::File>> {
        if let Some(parent) = self.path.parent() {
            reject_if_symlink(parent)?;
        }
        reject_if_symlink(&self.path)?;
        let mut options = OpenOptions::new();
        options.read(true);
        configure_no_follow(&mut options);
        match options.open(&self.path) {
            Ok(file) => {
                let meta = file.metadata()?;
                if is_symlink_or_reparse(&meta) || !meta.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "vault key path must be a regular file",
                    )
                    .into());
                }
                Ok(Some(file))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            #[cfg(unix)]
            Err(error) if error.raw_os_error() == Some(libc::ELOOP) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "vault key path must not be a symbolic link",
            )
            .into()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn create(&self) -> VaultResult<LoadedKey> {
        if let Some(parent) = self.path.parent() {
            reject_if_symlink(parent)?;
        }
        reject_if_symlink(&self.path)?;
        let key = VaultKey::generate()?;
        let wrapped = self.protector.protect(key.as_bytes())?;
        let staging = self.path.with_extension("key-new");
        let mut file = open_staging_new(&staging)?;
        let result = (|| -> io::Result<FileIdentity> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&wrapped)?;
            file.sync_all()?;
            let identity = FileIdentity::of(&file)?;
            drop(file);
            if let Some(parent) = self.path.parent() {
                reject_if_symlink(parent)?;
            }
            reject_if_symlink(&self.path)?;
            reject_if_symlink(&staging)?;
            fs::rename(&staging, &self.path)?;
            Ok(identity)
        })();
        match result {
            Ok(identity) => Ok(LoadedKey {
                key,
                file: identity,
            }),
            Err(err) => {
                let _ = fs::remove_file(&staging);
                Err(err.into())
            }
        }
    }

    pub(crate) fn remove(&self) -> VaultResult<()> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}
