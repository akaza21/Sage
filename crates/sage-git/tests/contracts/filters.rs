use std::fs;

use sage_core::error::AppResult;
use sage_domain::file_operations::GitFileMutationAction::Stage;
use sage_git::{batch::mutate_paths, commit::commit_staged, mutation::mutate_file};

use crate::support::{Repository, refusal, resource};

const POINTER: &str = "version https://git-lfs.github.com/spec/v1\noid sha256:4d7a\nsize 12345\n";

fn repository(attributes: &str) -> Repository {
    Repository::with(&[
        (".gitattributes", attributes.as_bytes()),
        ("a b.bin", POINTER.as_bytes()),
        ("plain.txt", b"one\n"),
    ])
}

impl Repository {
    fn stage_file(&self, path: &str) -> AppResult<()> {
        self.run(mutate_file(&self.workspace, &resource(path), Stage))
    }

    fn commit_index(&self, message: &str) -> AppResult<()> {
        self.run(commit_staged(&self.workspace, message))
    }

    fn staged_names(&self) -> String {
        self.git(&["diff", "--cached", "--name-only"])
    }
}

#[test]
fn a_whole_lfs_file_is_not_staged() {
    let repository = repository("*.bin filter=lfs\n");
    repository.write("a b.bin", "whole content");
    repository.write("plain.txt", "two\n");
    repository.write("new.bin", "whole content");
    for path in ["a b.bin", "new.bin"] {
        let refused = refusal(repository.stage_file(path));
        assert!(refused.contains(path) && refused.contains("lfs"));
    }
    let both = [resource("plain.txt"), resource("a b.bin")];
    let refused = refusal(repository.run(mutate_paths(&repository.workspace, &both, Stage)));
    assert!(refused.contains("a b.bin") && refused.contains("Git itself"));
    assert_eq!(repository.staged_names(), "");

    repository.write("new.bin", POINTER);
    fs::remove_file(repository.path("a b.bin")).unwrap();
    for path in ["plain.txt", "new.bin", "a b.bin"] {
        repository.stage_file(path).unwrap();
    }
    repository
        .commit_index("plain, pointer and deleted")
        .unwrap();
}

#[test]
fn a_filter_nobody_set_up_does_not_stop_staging() {
    for attributes in [
        "*.bin filter=sage-test-undefined\n",
        "*.bin filter=lfs\n*.bin -filter\n",
        "*.bin filter\n",
    ] {
        let repository = repository(attributes);
        repository.write("a b.bin", "changed\n");
        repository.stage_file("a b.bin").unwrap();
        repository.commit_index("changed").unwrap();
    }
}

#[test]
fn a_staged_whole_file_is_not_committed_where_a_pointer_belongs() {
    let repository = repository("*.bin filter=lfs\n");
    for whole in ["small".to_owned(), "large".repeat(1000)] {
        repository.write("a b.bin", &whole);
        repository.git(&["add", "."]);
        let refused = refusal(repository.commit_index("whole"));
        assert!(refused.contains("a b.bin") && refused.contains("pointer"));
    }
    repository.write("a b.bin", POINTER.replace("4d7a", "99ff"));
    repository.write("empty.bin", "");
    repository.git(&["add", "."]);
    repository.commit_index("pointers").unwrap();
    assert_eq!(repository.staged_names(), "");
}
