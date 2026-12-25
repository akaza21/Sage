use std::fs::{create_dir, read_to_string, write};
use std::path::Path;
use std::process::Command;

use gpui::{AppContext as _, TestAppContext};
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, EditorDocument};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_gpui::editor::resolve_post_save_dirty;
use sage_gpui::state::{EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};

mod project_with_chat;
use project_with_chat::ProjectWithChat;

fn file(root: &str, path: &str) -> ResourceRef {
    ResourceRef {
        root_id: root.into(),
        relative_path: path.into(),
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let mut git = Command::new("git");
    let ran = git.current_dir(repo).args(args).output().unwrap();
    let errors = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "git {args:?} failed: {errors}");
    String::from_utf8(ran.stdout).unwrap()
}

fn commit_first(repo: &Path, content: &str) {
    write(repo.join("notes.txt"), content).unwrap();
    git(repo, &["init", "-b", "main"]);
    for (setting, value) in [
        ("core.autocrlf", "false"),
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
    ] {
        git(repo, &["config", setting, value]);
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "first"]);
}

#[test]
fn a_commit_and_a_diff_take_only_the_changes_that_were_asked_for() {
    let at = ProjectWithChat::new();
    let (first, second) = (at.folder.join("repo"), at.folder.join("second"));
    create_dir(&second).unwrap();
    commit_first(&first, "one\ntwo\nthree\n");
    commit_first(&second, "one\n");
    let id = &at.project.id;
    let roots = at.runtime.add_project_root(id, &second).unwrap().roots;
    let [notes, second_notes] = [0, 1].map(|root: usize| file(&roots[root].id, "notes.txt"));

    write(first.join("notes.txt"), "STAGED\ntwo\nthree\n").unwrap();
    write(second.join("notes.txt"), "changed\n").unwrap();
    at.runtime.git_stage(id, &notes).unwrap();
    at.runtime.git_stage(id, &second_notes).unwrap();
    write(first.join("notes.txt"), "STAGED\ntwo\nLATER\n").unwrap();
    for (scope, shown) in [
        (GitDiffScope::Staged, "STAGED"),
        (GitDiffScope::Unstaged, "LATER"),
    ] {
        let diff = at.runtime.git_scoped_file_diff(id, &notes, Some(scope));
        let hunks = diff.unwrap().hunks;
        let lines = hunks.iter().flat_map(|hunk| &hunk.lines);
        let added = lines.filter(|line| line.kind == "added");
        let added: Vec<_> = added.map(|line| line.text.trim_end()).collect();
        assert_eq!(added, [shown]);
    }

    let root = &second_notes.root_id;
    at.runtime.git_commit(id, root, "only the second").unwrap();
    let last = |repo| git(repo, &["log", "-1", "--pretty=%s"]);
    assert_eq!(last(&second).trim(), "only the second");
    assert_eq!(last(&first).trim(), "first");
    assert_eq!(git(&second, &["status", "--porcelain"]), "");
    assert_eq!(git(&first, &["status", "--porcelain"]), "MM notes.txt\n");
}

#[test]
fn a_file_that_changed_on_disk_is_overwritten_only_when_you_say_so() {
    let at = ProjectWithChat::new();
    let id = &at.project.id;
    let path = at.folder.join("repo/app.rs");
    write(&path, "start\n").unwrap();
    let app = file(&at.project.roots[0].id, "app.rs");
    let opened = at.runtime.open_editor_document(id, &app).unwrap();
    write(&path, "disk\n").unwrap();
    let snapshot = |document: &EditorDocument, content: &str| BufferSnapshotRequest {
        resource: app.clone(),
        base: document.base.clone(),
        line_ending: document.line_ending.clone(),
        encoding: document.encoding,
        content: content.into(),
        revision: document.buffer.revision + 1,
    };
    let saving = at
        .runtime
        .save_editor_document(id, snapshot(&opened, "mine\n"));
    let conflict = saving.unwrap();
    assert_eq!(conflict.outcome, "conflict");
    assert_eq!(read_to_string(&path).unwrap(), "disk\n");

    let overwrite = BufferRebaseRequest {
        resource: app.clone(),
        expected_disk: conflict.document.disk,
        line_ending: opened.line_ending.clone(),
        encoding: opened.encoding,
        content: "mine\n".into(),
        revision: conflict.document.buffer.revision + 1,
    };
    let saved = at.runtime.rebase_and_save_editor_document(id, overwrite);
    assert_eq!(saved.unwrap().outcome, "saved");
    assert_eq!(read_to_string(&path).unwrap(), "mine\n");

    write(&path, "disk again\n").unwrap();
    let reloaded = at.runtime.discard_editor_document(id, &app).unwrap();
    assert_eq!(reloaded.buffer.content, "disk again\n");

    let other_repo = at.folder.join("other");
    create_dir(&other_repo).unwrap();
    let other = at.runtime.create_project(&other_repo).unwrap();
    let other = other.project.unwrap().id;
    assert!(at.runtime.list_directory(&other, &app.root_id, "").is_err());
    assert!(at.runtime.open_editor_document(&other, &app).is_err());
    let blocked = snapshot(&reloaded, "blocked");
    assert!(at.runtime.save_editor_document(&other, blocked).is_err());
    assert_eq!(read_to_string(&path).unwrap(), "disk again\n");

    assert!(!resolve_post_save_dirty("text", "text", 7, 7));
    assert!(resolve_post_save_dirty("text", "text typed", 7, 8));
}

#[gpui::test]
fn files_with_unsaved_text_stay_open_when_many_others_open(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let root = &at.project.roots[0].id;
    let state = cx.new(|_| WorkbenchState::new(at.runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat(at.chat.clone(), cx);
        s.open_file_tab(file(root, "unsaved.rs"), cx);
        let edit_all = |s: &mut WorkbenchState| {
            for tab in &mut s.editor_tabs {
                if let EditorTabKind::File { dirty, .. } = &mut tab.kind {
                    *dirty = true;
                }
            }
        };
        let is_open =
            |s: &WorkbenchState, title: &str| s.editor_tabs.iter().any(|tab| tab.title == title);
        edit_all(s);
        for number in 0..MAX_EDITOR_TABS + 5 {
            s.open_file_tab(file(root, &format!("{number}.rs")), cx);
        }
        assert_eq!(s.editor_tabs.len(), MAX_EDITOR_TABS);
        assert!(is_open(s, "unsaved.rs"));

        edit_all(s);
        s.toasts.clear();
        s.open_file_tab(file(root, "refused.rs"), cx);
        assert!(!is_open(s, "refused.rs"));
        assert!(s.toasts.iter().any(|toast| toast.is_error));
    });
}
