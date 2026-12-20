//! Contracts: `KeyFile` roundtrip, Unix `0o600`, and symlink refusal at key & staging paths.

use std::{fs, io, sync::Arc};

use sage_browser::{KeyFile, KeyProtector, VaultError, VaultResult};
use zeroize::Zeroizing;

struct TagProtector;
impl KeyProtector for TagProtector {
    fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>> {
        Ok([&[0xA5][..], key].concat())
    }
    fn unprotect(&self, wrapped: &[u8]) -> VaultResult<Zeroizing<Vec<u8>>> {
        wrapped
            .strip_prefix(&[0xA5])
            .map(|rest| Zeroizing::new(rest.to_vec()))
            .ok_or(VaultError::KeyLost)
    }
}

#[test]
fn key_file_roundtrips_enforces_unix_0600_and_refuses_symlinks() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-key-store");
    let key_path = dir.join("passwords.key");
    let store = KeyFile::new(key_path.clone(), Arc::new(TagProtector));
    assert!(store.load().unwrap().is_none());
    let created = store.create().unwrap();
    let loaded = store.load().unwrap().expect("created key must reload");
    assert!(store.still_holds(&created).unwrap() && store.still_holds(&loaded).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::symlink_metadata(&key_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let decoy = dir.join("decoy.txt");
    fs::write(&decoy, b"keep").unwrap();
    for (link, target) in [
        (dir.join("a.key"), dir.join("a.key")),
        (dir.join("b.key-new"), dir.join("b.key")),
    ] {
        #[cfg(unix)]
        std::os::unix::fs::symlink(&decoy, &link).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&decoy, &link).is_err() {
            break;
        }
        let kf = KeyFile::new(target.clone(), Arc::new(TagProtector));
        assert!(
            matches!(kf.create(), Err(VaultError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied)
        );
        if link == target {
            assert!(
                matches!(kf.load(), Err(VaultError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied)
            );
        }
        assert_eq!(fs::read(&decoy).unwrap(), b"keep");
    }
}
