use std::fs;

use sage_domain::resource::ResourceRef;
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::{ListDirectoryOptions, Workspace};

#[test]
fn list_directory_with_options_caps_entries_omits_byte_len_and_skips_ignored_dirs() {
    let dir = TestTempDir::new("sage-list-dir-cap");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::create_dir_all(dir.join("node_modules")).unwrap();
    fs::create_dir_all(dir.join("target")).unwrap();
    for idx in 0..650 {
        fs::write(dir.join(format!("file_{idx:04}.ts")), "export {};\n").unwrap();
    }
    let ws = Workspace::open("proj-cap", "root-cap", &dir).unwrap();
    let root_ref = ResourceRef {
        root_id: "root-cap".into(),
        relative_path: String::new(),
    };

    let listing = ws
        .list_directory_with_options(
            &root_ref,
            ListDirectoryOptions {
                max_entries: Some(500),
                include_byte_len: false,
                hide_ignored: false,
                excluded: None,
                skip_root_target: true,
                ignore_rules: None,
            },
        )
        .unwrap();

    assert!(listing.truncated);
    assert_eq!(listing.entries.len(), 500);
    assert!(listing.entries.iter().all(|e| e.byte_len.is_none()));
    assert!(
        !listing
            .entries
            .iter()
            .any(|e| matches!(e.name.as_str(), ".git" | "node_modules" | "target"))
    );
}

#[test]
fn list_directory_skips_vanished_entries_and_case_folded_skips() {
    let dir = TestTempDir::new("sage-list-dir-skip");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/kept.rs"), "pub fn ok() {}\n").unwrap();
    #[cfg(windows)]
    fs::create_dir_all(dir.join(".GIT")).unwrap();
    let ws = Workspace::open("proj-skip", "root-skip", &dir).unwrap();
    let listing = ws
        .list_directory_with_options(
            &ResourceRef {
                root_id: "root-skip".into(),
                relative_path: String::new(),
            },
            ListDirectoryOptions::default(),
        )
        .unwrap();
    assert_eq!(
        listing
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["src"]
    );
}

#[test]
fn list_directory_preserves_folders_first_when_files_exceed_cap() {
    let dir = TestTempDir::new("sage-list-dir-folders-first");
    for idx in 0..600 {
        fs::write(dir.join(format!("a_{idx:04}.ts")), "export {};\n").unwrap();
    }
    fs::create_dir_all(dir.join("zz_src")).unwrap();
    let ws = Workspace::open("proj-folders", "root-folders", &dir).unwrap();
    let listing = ws
        .list_directory_with_options(
            &ResourceRef {
                root_id: "root-folders".into(),
                relative_path: String::new(),
            },
            ListDirectoryOptions {
                max_entries: Some(500),
                include_byte_len: false,
                hide_ignored: false,
                excluded: None,
                skip_root_target: true,
                ignore_rules: None,
            },
        )
        .unwrap();

    assert!(listing.truncated);
    assert_eq!(listing.entries.len(), 500);
    assert_eq!(listing.entries[0].name, "zz_src");
    assert_eq!(listing.entries[0].kind, "directory");
    assert_eq!(listing.entries[1].name, "a_0000.ts");
    assert_eq!(listing.entries[499].name, "a_0498.ts");
}
