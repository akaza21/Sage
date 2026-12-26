use sage_test_support::temp_dir::TestTempDir;

use super::*;

fn fixture_workspace() -> (TestTempDir, Workspace) {
    let root = TestTempDir::new("sage-workspace");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
    (root, workspace)
}

#[test]
fn registered_root_accepts_canonical_spelling_and_refuses_aliases() {
    let (_root, workspace) = fixture_workspace();
    let canonical = workspace.root();
    assert!(Workspace::open_registered_root("project", "root", canonical).is_ok());
    // PathBuf::push normalizes dots in Windows verbatim paths. Keep the
    // actual noncanonical input spelling for the admission check.
    let mut dotted = canonical.as_os_str().to_owned();
    dotted.push(std::path::MAIN_SEPARATOR_STR);
    dotted.push(".");
    assert!(Workspace::open_registered_root("project", "root", Path::new(&dotted)).is_err());
    #[cfg(unix)]
    {
        let links = TestTempDir::new("sage-workspace-links");
        let alias = links.join("alias");
        std::os::unix::fs::symlink(canonical, &alias).unwrap();
        assert!(Workspace::open("project", "root", &alias).is_ok());
        assert!(Workspace::open_registered_root("project", "root", &alias).is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_sage_cannot_open_leaves_the_rest_of_the_folder_listed() {
    use std::os::unix::ffi::OsStrExt as _;
    let (root, workspace) = fixture_workspace();
    fs::write(root.join("a\\b.txt"), "").unwrap();
    fs::write(root.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt")), "").unwrap();
    let listing = workspace
        .list_directory(&workspace.resource_unchecked(""))
        .unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, "src");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn marks_ignored_entries_and_everything_inside_an_ignored_folder() {
    let (root, workspace) = fixture_workspace();
    fs::write(root.join(".gitignore"), "*.log\ntarget/\n").unwrap();
    fs::write(root.join("debug.log"), "").unwrap();
    fs::create_dir_all(root.join("target/debug")).unwrap();
    fs::write(root.join("target/debug/app"), "").unwrap();
    let ignored = |relative: &str| {
        workspace
            .list_directory(&workspace.resource_unchecked(relative))
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| (entry.name, entry.ignored))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ignored(""),
        [
            ("src".to_string(), false),
            ("target".to_string(), true),
            (".gitignore".to_string(), false),
            ("debug.log".to_string(), true),
        ]
    );
    assert_eq!(ignored("target/debug"), [("app".to_string(), true)]);
}

#[test]
fn reads_only_the_exact_spelling_of_a_path_inside_the_root() {
    let (_root, workspace) = fixture_workspace();
    let read = |path: &str| workspace.read_text_file(&workspace.resource_unchecked(path));
    assert_eq!(read("src/main.rs").unwrap().content, "fn main() {}\n");
    for alias in [
        "../outside.txt",
        "src/./main.rs",
        "src//main.rs",
        "src\\main.rs",
    ] {
        assert!(read(alias).is_err(), "read {alias}");
    }
    #[cfg(windows)]
    assert!(read("SRC/MAIN.RS").is_err());
    assert!(matches!(
        workspace.list_directory(&workspace.resource_unchecked("back\\slash")),
        Err(AppError::InvalidRequest(message))
            if message.contains("canonical root-relative spelling")
    ));
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_waiting_for_a_writer() {
    use std::{ffi::CString, time::Duration};

    let (root, workspace) = fixture_workspace();
    let fifo = root.join("in-root.fifo");
    let name = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `name` is a valid, NUL-terminated path in this test root.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let resource = workspace.resource("in-root.fifo").unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || sender.send(workspace.read_text_file(&resource)));
    let result = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("opening the FIFO must not block");
    assert!(result.is_err());
}

#[cfg(unix)]
#[test]
fn held_handle_read_rejects_a_final_symlink_and_parent_swap() {
    use std::os::unix::fs::symlink;

    let (root, workspace) = fixture_workspace();
    let outside = TestTempDir::new("sage-workspace-outside");
    fs::write(outside.join("main.rs"), "outside\n").unwrap();
    let read = |path: &str| workspace.read_text_file(&workspace.resource_unchecked(path));

    symlink(outside.join("main.rs"), root.join("link.rs")).unwrap();
    assert!(read("link.rs").is_err());
    fs::rename(root.join("src"), root.join("src-old")).unwrap();
    symlink(&*outside, root.join("src")).unwrap();
    assert!(read("src/main.rs").is_err());
}

#[test]
fn lists_directories_past_five_hundred_entries_deterministically() {
    let (root, workspace) = fixture_workspace();
    let names = (0..600)
        .map(|index| format!("item-{index:04}.ts"))
        .collect::<Vec<_>>();
    for name in names.iter().rev() {
        fs::write(root.join("src").join(name), "").unwrap();
    }
    fs::remove_file(root.join("src/main.rs")).unwrap();
    let listing = workspace
        .list_directory(&workspace.resource_unchecked("src"))
        .unwrap();
    assert!(!listing.truncated);
    let listed = listing.entries.into_iter().map(|entry| entry.name);
    assert_eq!(listed.collect::<Vec<_>>(), names);
}
