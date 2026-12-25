use std::fs;

use sage_domain::resource::ResourceRef;

use crate::Workspace;

struct Fixture {
    workspace: Workspace,
    root: sage_test_support::temp_dir::TestTempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = sage_test_support::temp_dir::TestTempDir::new("sage-file-rename");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/old.rs"), "preserve\n").unwrap();
        let workspace = Workspace::open("project", "root", root.path()).unwrap();
        Self { workspace, root }
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }
}

fn at(path: &str) -> ResourceRef {
    ResourceRef {
        root_id: "root".into(),
        relative_path: path.into(),
    }
}

#[test]
fn a_file_and_a_folder_keep_their_content_under_the_new_name_also_when_only_letter_case_changes() {
    let fixture = Fixture::new();
    for (source, name, target, file) in [
        ("src/old.rs", "new.rs", "src/new.rs", "src/new.rs"),
        ("src/new.rs", "NEW.rs", "src/NEW.rs", "src/NEW.rs"),
        ("src", "lib", "lib", "lib/NEW.rs"),
        ("lib", "Lib", "Lib", "Lib/NEW.rs"),
    ] {
        let renamed = fixture.workspace.rename_entry(&at(source), name).unwrap();
        assert_eq!(renamed, at(target));
        assert_eq!(fixture.text(file), "preserve\n");
        let (folder, _) = target.rsplit_once('/').unwrap_or_default();
        let listed = fixture.workspace.list_directory(&at(folder)).unwrap();
        let names: Vec<_> = listed.entries.iter().map(|entry| &entry.name).collect();
        assert_eq!(names, [name]);
    }
}

#[test]
fn a_rename_never_replaces_anything_or_leaves_its_folder() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("src/new.rs"), "target\n").unwrap();
    fs::create_dir_all(fixture.root.join("empty")).unwrap();
    for (source, name) in [
        ("src/old.rs", "new.rs"),
        ("src/old.rs", "../escape"),
        ("src", "empty"),
        ("empty", "src"),
    ] {
        assert!(fixture.workspace.rename_entry(&at(source), name).is_err());
    }
    assert!(fixture.root.join("empty").is_dir());
    let texts = (fixture.text("src/old.rs"), fixture.text("src/new.rs"));
    assert_eq!(texts, ("preserve\n".into(), "target\n".into()));
}

#[test]
fn moves_a_file_to_another_folder_and_never_onto_another_file() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("old.rs"), "top\n").unwrap();
    fs::create_dir_all(fixture.root.join("lib/deep")).unwrap();
    let source = at("src/old.rs");
    for (source, folder) in [("src/old.rs", ""), ("src/old.rs", "src"), ("src", "lib")] {
        assert!(
            fixture
                .workspace
                .move_file(&at(source), &at(folder))
                .is_err()
        );
    }
    let texts = (fixture.text("src/old.rs"), fixture.text("old.rs"));
    assert_eq!(texts, ("preserve\n".into(), "top\n".into()));

    let moved = fixture.workspace.move_file(&source, &at("lib/deep"));
    assert_eq!(moved.unwrap(), at("lib/deep/old.rs"));
    assert!(!fixture.root.join("src/old.rs").exists());
    assert_eq!(fixture.text("lib/deep/old.rs"), "preserve\n");
}

#[test]
fn a_link_is_neither_renamed_nor_followed() {
    let fixture = Fixture::new();
    let (file, folder) = (fixture.root.join("src/old.rs"), fixture.root.join("src"));
    let (file_link, folder_link) = (fixture.root.join("link.rs"), fixture.root.join("linked"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(file, file_link).unwrap();
        std::os::unix::fs::symlink(folder, folder_link).unwrap();
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(file, file_link).unwrap();
        std::os::windows::fs::symlink_dir(folder, folder_link).unwrap();
    }
    for source in ["link.rs", "linked", "linked/old.rs"] {
        let renamed = fixture.workspace.rename_entry(&at(source), "renamed");
        assert!(renamed.is_err());
    }
    assert_eq!(fixture.text("link.rs"), "preserve\n");
    assert_eq!(fixture.text("linked/old.rs"), "preserve\n");
}
