use std::fs;

use sage_domain::file_operations::TrashResourceKind::{EmptyFolder, File};
use sage_test_support::temp_dir::TestTempDir;

use crate::Workspace;

fn fixture() -> (TestTempDir, Workspace) {
    let root = TestTempDir::new("sage-resource-trash");
    fs::create_dir_all(root.join("src/empty")).unwrap();
    fs::create_dir_all(root.join("src/nonempty")).unwrap();
    fs::create_dir_all(root.join("src/dotgit/.git")).unwrap();
    fs::write(root.join("src/file.rs"), "preserve\n").unwrap();
    fs::write(root.join("src/nonempty/child.rs"), "preserve\n").unwrap();
    let workspace = Workspace::open("project", "root", &root).unwrap();
    (root, workspace)
}

#[test]
fn only_a_file_or_an_empty_folder_below_the_root_may_go_to_the_trash() {
    let (_root, workspace) = fixture();
    for (path, kind, admitted) in [
        ("src/file.rs", File, true),
        ("src/empty", EmptyFolder, true),
        ("", EmptyFolder, false),
        ("src/file.rs", EmptyFolder, false),
        ("src/nonempty", EmptyFolder, false),
        ("src/dotgit", EmptyFolder, false),
    ] {
        let source = workspace.resource_unchecked(path);
        let parent = workspace.preflight_resource_trash(&source, kind).ok();
        assert_eq!(
            parent.map(|parent| parent.relative_path),
            admitted.then(|| "src".to_owned()),
            "{path:?} as {kind:?}"
        );
    }
}

#[test]
fn a_backend_warning_keeps_the_outcome_unconfirmed_even_when_the_name_is_gone() {
    let (root, workspace) = fixture();
    let source = workspace.resource("src/file.rs").unwrap();
    let parent = workspace.resource("src").unwrap();
    fs::remove_file(root.join("src/file.rs")).unwrap();

    for warning in [Some("a different item reached the trash".to_owned()), None] {
        let commit = super::commit_from_observation(
            &source,
            parent.clone(),
            super::platform::TrashObservation {
                warning: warning.clone(),
                listing: workspace.list_directory(&parent),
                source_absent_confirmed: true,
            },
        );
        assert_eq!(commit.resource_confirmed, warning.is_none());
        assert_eq!(commit.warning, warning);
    }
}
