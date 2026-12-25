use std::fs;

use sage_test_support::temp_dir::TestTempDir;

use super::*;

fn fixture() -> (TestTempDir, Workspace) {
    let root = TestTempDir::new("sage-file-create");
    fs::create_dir_all(root.join("src")).unwrap();
    let workspace = Workspace::open("project-a", "root-a", &root).unwrap();
    (root, workspace)
}

fn parent(path: &str) -> ResourceRef {
    ResourceRef {
        root_id: "root-a".into(),
        relative_path: path.into(),
    }
}

fn is_listed(result: &FileCreateCommit) -> bool {
    let mut entries = result.parent_listing.entries.iter();
    entries.any(|entry| entry.resource == result.resource)
}

fn injected_sync_failure(_: &fs::File) -> std::io::Result<()> {
    Err(std::io::Error::other("injected sync failure"))
}

fn injected_listing_failure(_: &Workspace, _: &ResourceRef) -> AppResult<DirectoryListing> {
    Err(AppError::InvalidRequest("injected listing failure".into()))
}

#[test]
fn creates_one_empty_file_or_folder_without_overwriting() {
    let (root, workspace) = fixture();
    let source = parent("src");
    let file = workspace.create_empty_file(&source, "new.rs").unwrap();
    let folder = workspace.create_directory(&source, "nested").unwrap();
    for (result, path) in [(file, "src/new.rs"), (folder, "src/nested")] {
        assert_eq!(result.resource.relative_path, path);
        assert!(result.resource_confirmed, "{path}");
        assert!(result.warning.is_none(), "{path}");
        assert!(is_listed(&result), "{path}");
    }
    assert_eq!(fs::read(root.join("src/new.rs")).unwrap(), b"");
    assert!(root.join("src/nested").is_dir());

    fs::write(root.join("src/new.rs"), "preserve\n").unwrap();
    fs::write(root.join("src/nested/child.rs"), "preserve\n").unwrap();
    assert!(workspace.create_empty_file(&source, "new.rs").is_err());
    assert!(workspace.create_directory(&source, "nested").is_err());
    for path in ["src/new.rs", "src/nested/child.rs"] {
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "preserve\n");
    }
}

#[test]
fn a_folder_replaced_after_its_creation_is_not_confirmed() {
    let (root, workspace) = fixture();
    let target = root.join("src/raced");
    let mut replaced = false;
    let result = workspace
        .create_directory_with(
            &parent("src"),
            "raced",
            |_| Ok(()),
            |_| Ok(()),
            |workspace, parent| {
                replaced = fs::remove_dir(&target).is_ok();
                if replaced {
                    fs::create_dir(&target).unwrap();
                }
                workspace.list_directory(parent)
            },
            || {},
        )
        .unwrap();
    assert!(replaced || cfg!(windows));
    assert!(!(replaced && result.resource_confirmed));
    assert!(target.is_dir());
}

#[test]
fn sync_and_listing_failures_after_the_creation_still_report_the_new_resource() {
    let (root, workspace) = fixture();
    let file = workspace
        .create_empty_file_with(
            &parent("src"),
            "warning.rs",
            |_| Ok(()),
            injected_sync_failure,
            injected_listing_failure,
        )
        .unwrap();
    let folder = workspace
        .create_directory_with(
            &parent("src"),
            "warning",
            |_| Ok(()),
            injected_sync_failure,
            injected_listing_failure,
            || {},
        )
        .unwrap();
    for result in [file, folder] {
        let path = &result.resource.relative_path;
        assert!(result.resource_confirmed, "{path}");
        assert!(is_listed(&result), "{path}");
        let warning = result.warning.as_deref().unwrap();
        assert!(warning.contains("durability"), "{path}: {warning}");
        assert!(warning.contains("Explorer refresh"), "{path}: {warning}");
    }
    assert!(root.join("src/warning.rs").is_file());
    assert!(root.join("src/warning").is_dir());
}

#[cfg(unix)]
#[test]
fn a_parent_renamed_during_the_creation_never_invents_the_old_path() {
    let (root, workspace) = fixture();
    let visible = root.join("src");
    let moved = root.join("moved");
    let file = workspace
        .create_empty_file_with(
            &parent("src"),
            "new.rs",
            |_| fs::rename(&visible, &moved),
            |_| Ok(()),
            injected_listing_failure,
        )
        .unwrap();
    assert!(moved.join("new.rs").is_file());

    fs::rename(&moved, &visible).unwrap();
    let folder = workspace
        .create_directory_with(
            &parent("src"),
            "nested",
            |_| fs::rename(&visible, &moved),
            |_| Ok(()),
            injected_listing_failure,
            || {},
        )
        .unwrap();
    assert!(moved.join("nested").is_dir());
    for result in [file, folder] {
        let path = &result.resource.relative_path;
        assert!(!result.resource_confirmed, "{path}");
        assert!(!is_listed(&result), "{path}");
        assert!(result.warning.unwrap().contains("unknown"), "{path}");
    }
}

#[test]
fn enforces_portable_name_and_utf8_path_bounds() {
    assert!(validate_new_file_basename(&"a".repeat(255)).is_ok());
    assert!(validate_new_file_basename(&"a".repeat(256)).is_err());
    assert!(validate_new_file_basename(&"\u{e9}".repeat(128)).is_err());
    for invalid in [
        "..", "a/b", "a\\b", "CON", "nul.txt", "COM1.js", "lpt9", "COM¹", "lpt².md", "bad.",
        "bad ", "a\0b", "a\u{7f}b", "a*b",
    ] {
        assert!(
            validate_new_file_basename(invalid).is_err(),
            "accepted {invalid:?}"
        );
    }
    assert!(validate_new_file_path(&"a".repeat(16_382), "x").is_ok());
    assert!(validate_new_file_path(&"a".repeat(16_383), "x").is_err());
}

#[cfg(windows)]
#[test]
fn existing_directory_writer_blocks_creation() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    let (root, workspace) = fixture();
    let _writer = fs::OpenOptions::new()
        .access_mode(FILE_ADD_FILE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root.join("src"))
        .unwrap();
    let source = parent("src");
    assert!(workspace.create_empty_file(&source, "blocked.rs").is_err());
    assert!(workspace.create_directory(&source, "blocked").is_err());
    assert_eq!(fs::read_dir(root.join("src")).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn held_parent_authority_blocks_replacement_during_creation() {
    let (root, workspace) = fixture();
    let refuse_move = || assert!(fs::rename(root.join("src"), root.join("moved")).is_err());
    workspace
        .create_empty_file_with(
            &parent("src"),
            "anchored.rs",
            |_| {
                refuse_move();
                Ok(())
            },
            |file| file.sync_all(),
            |workspace, parent| {
                refuse_move();
                workspace.list_directory(parent)
            },
        )
        .unwrap();
    workspace
        .create_directory_with(
            &parent("src"),
            "anchored",
            |_| {
                refuse_move();
                Ok(())
            },
            |_| Ok(()),
            |workspace, parent| {
                refuse_move();
                workspace.list_directory(parent)
            },
            || {},
        )
        .unwrap();
    assert!(root.join("src/anchored.rs").is_file());
    assert!(root.join("src/anchored").is_dir());
}

#[test]
fn rejects_parent_aliases_and_links_before_creation() {
    let (root, workspace) = fixture();
    let outside = TestTempDir::new("sage-file-create-outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&*outside, root.join("link")).unwrap();
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_dir(&*outside, root.join("link"));

    for alias in ["../src", "src/..", "src\\nested", "src//nested", "link"] {
        let source = parent(alias);
        assert!(
            workspace.create_empty_file(&source, "blocked.rs").is_err(),
            "created a file in {alias:?}"
        );
        assert!(
            workspace.create_directory(&source, "blocked").is_err(),
            "created a folder in {alias:?}"
        );
    }
    assert_eq!(fs::read_dir(root.join("src")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&*outside).unwrap().count(), 0);
}

#[test]
fn rejects_workspace_root_identity_drift_without_creating() {
    let (root, workspace) = fixture();
    let moved = TestTempDir::unique("sage-file-create-original");
    fs::rename(&*root, &*moved).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    let error = workspace
        .create_empty_file(&parent("src"), "escaped.rs")
        .unwrap_err();
    assert!(error.to_string().contains("identity changed"));
    assert!(!root.join("src/escaped.rs").exists());
    assert!(!moved.join("src/escaped.rs").exists());
}
