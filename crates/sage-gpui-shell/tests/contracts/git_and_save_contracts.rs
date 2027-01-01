use std::collections::BTreeMap;
use std::fs::{create_dir, read_to_string, write};
use std::path::Path;
use std::process::Command;

use gpui::{AppContext as _, ClipboardItem, Modifiers, TestAppContext, px, size};
use gpui_component::input::{Paste, Redo, Undo};
use sage_domain::chat::WorkbenchWindowMode::Editor;
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, EditorDocument};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{EditorTabKind, MAX_EDITOR_TABS, SideCommand, WorkbenchState};
use sage_gpui_editor::editor::{FindInFile, ReplaceAllInFile, ReplaceInFile, SaveFile};
use sage_gpui_shell::shell::WorkbenchView;
use sage_test_support::TestTempDir;
use sage_workbench_store::EditorBufferStore as _;

use crate::editor_steps::{click, settle, wait_until};
use crate::project_with_chat::ProjectWithChat;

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
        .save_editor_document_direct_with_stat(id, snapshot(&opened, "mine\n"))
        .map(|(saved, _)| saved);
    let conflict = saving.unwrap();
    assert_eq!(conflict.outcome, "conflict");
    assert_eq!(read_to_string(&path).unwrap(), "disk\n");

    // Fill SQLite recovery quota to capacity; Keep mine & Save As still succeed via save_direct.
    for i in 0..sage_acp_store::MAX_DIRTY_BUFFERS {
        let name = format!("quota_{i}.txt");
        write(at.folder.join("repo").join(&name), "a\n").unwrap();
        let q_res = file(&at.project.roots[0].id, &name);
        let q_doc = at.runtime.open_editor_document(id, &q_res).unwrap();
        let latest = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        at.runtime
            .keep_unsaved_text(id, snapshot(&q_doc, "b\n"), &latest)
            .unwrap();
    }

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

    let save_as_target = file(&at.project.roots[0].id, "copied.rs");
    let save_as_req = BufferRebaseRequest {
        resource: save_as_target,
        expected_disk: conflict.document.base,
        line_ending: opened.line_ending,
        encoding: opened.encoding,
        content: "saved as\n".into(),
        revision: 1,
    };
    let saved_as = at.runtime.save_editor_text_as(id, save_as_req).unwrap();
    assert_eq!(saved_as.outcome, "saved");
    assert_eq!(
        read_to_string(at.folder.join("repo/copied.rs")).unwrap(),
        "saved as\n"
    );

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
    assert!(
        at.runtime
            .save_editor_document_direct_with_stat(&other, blocked)
            .is_err()
    );
    assert_eq!(read_to_string(&path).unwrap(), "disk again\n");
}

#[gpui::test]
fn chunked_single_line_file_blocks_replace_and_never_corrupts_disk(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-ed1-chunked");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".to_owned(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();

    let repo = base.join("repo");
    create_dir(&repo).unwrap();
    let original = "var tok=1;".repeat(8_000);
    assert!(original.len() > sage_editor::MAX_SAFE_SINGLE_LINE_BYTES);
    let min_path = repo.join("bundle.min.js");
    write(&min_path, &original).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let res = file(&proj.roots[0].id, "bundle.min.js");

    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = state.clone();
    let (shell, vcx) = cx.add_window_view(move |window, cx| WorkbenchView::new(shown, window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(vcx);

    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_file_tab(res.clone(), cx);
    });
    wait_until(vcx, "chunked file loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);

    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());
    // Display text is chunked into <= 4 KiB lines while CodeDocument remains unchunked & read-only.
    let displayed = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert!(displayed.lines().count() > 1);

    vcx.dispatch_action(ReplaceInFile);
    settle(vcx);
    assert!(vcx.debug_bounds("code-replace-one").is_none());
    assert!(vcx.debug_bounds("code-replace-all").is_none());

    // Clicking the Replace toggle must also stay blocked on a chunked tab.
    if let Some(toggle) = vcx.debug_bounds("code-find-replace-row") {
        vcx.simulate_click(toggle.center(), Modifiers::default());
        settle(vcx);
    }
    assert!(vcx.debug_bounds("code-replace-one").is_none());

    vcx.dispatch_action(FindInFile);
    settle(vcx);
    vcx.simulate_input("tok");
    settle(vcx);
    vcx.dispatch_action(ReplaceAllInFile);
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);
    vcx.simulate_input("corrupted");
    vcx.write_to_clipboard(ClipboardItem::new_string("corrupted".into()));
    vcx.dispatch_action(Paste);
    vcx.dispatch_action(SaveFile);
    settle(vcx);

    let after_attempt = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert_eq!(after_attempt, displayed);
    let is_dirty = state.read_with(vcx, |s, _| {
        s.editor_tabs
            .iter()
            .any(|t| matches!(t.kind, EditorTabKind::File { dirty: true, .. }))
    });
    assert!(!is_dirty, "chunked read-only file must never become dirty");
    assert_eq!(read_to_string(&min_path).unwrap(), original);

    vcx.simulate_keystrokes("escape secondary-a secondary-c");
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(&*original));

    vcx.simulate_keystrokes("escape");
    click(vcx, "code-edit-anyway");
    vcx.simulate_input("typed ");
    settle(vcx);
    let text = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert_eq!(text, format!("typed {original}"));
}

#[gpui::test]
fn long_line_paste_keeps_save_recovery_and_undo_working(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-long-paste-save-undo");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".to_owned(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();

    let repo = base.join("repo");
    create_dir(&repo).unwrap();
    let one_path = repo.join("one.txt");
    write(&one_path, "").unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let res = file(&proj.roots[0].id, "one.txt");

    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = state.clone();
    let (shell, vcx) = cx.add_window_view(move |window, cx| WorkbenchView::new(shown, window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(vcx);

    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_file_tab(res, cx);
    });
    wait_until(vcx, "one.txt loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);

    vcx.simulate_input("abc");
    let pasted = "x".repeat(70_000);
    vcx.write_to_clipboard(ClipboardItem::new_string(pasted.clone()));
    vcx.dispatch_action(Paste);
    settle(vcx);
    vcx.simulate_input(" two");
    settle(vcx);

    // Recovery copy must be persisted for a long line too.
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    settle(vcx);
    assert_eq!(
        rt.database().unsaved_editor_files(&proj.id).unwrap().len(),
        1
    );

    vcx.dispatch_action(SaveFile);
    let expected = format!("abc{pasted} two");
    wait_until(vcx, "one.txt saved with pasted long line", |vcx| {
        read_to_string(&one_path).ok().as_deref() == Some(expected.as_str())
            && state.read_with(vcx, |s, _| {
                !s.editor_tabs
                    .iter()
                    .any(|t| matches!(t.kind, EditorTabKind::File { dirty: true, .. }))
            })
    });

    for _ in 0..2 {
        vcx.dispatch_action(Undo);
        settle(vcx);
    }
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());
    assert_eq!(
        editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap()),
        "abc"
    );
}

#[gpui::test]
fn undo_and_redo_avoid_phantom_text_and_respect_split_owner(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-undo-phantom-split");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".to_owned(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();

    let repo = base.join("repo");
    create_dir(&repo).unwrap();
    write(repo.join("edit.txt"), "abc xyz").unwrap();
    write(repo.join("split.txt"), "").unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();

    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = state.clone();
    let (shell, vcx) = cx.add_window_view(move |window, cx| WorkbenchView::new(shown, window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(vcx);

    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_file_tab(file(&proj.roots[0].id, "edit.txt"), cx);
    });
    wait_until(vcx, "edit.txt loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());
    let text = |vcx: &gpui::VisualTestContext| {
        editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap())
    };

    // 1. 3x Backspace -> repeated Undo must return to "abc xyz" with zero phantom text.
    vcx.simulate_keystrokes("end backspace backspace backspace");
    settle(vcx);
    assert_eq!(text(vcx), "abc ");
    for _ in 0..4 {
        vcx.dispatch_action(Undo);
        settle(vcx);
    }
    assert_eq!(text(vcx), "abc xyz");

    // 2. 3x Delete -> Undo -> Redo.
    vcx.simulate_keystrokes("home delete delete delete");
    settle(vcx);
    assert_eq!(text(vcx), " xyz");
    for _ in 0..3 {
        vcx.dispatch_action(Undo);
        settle(vcx);
    }
    assert_eq!(text(vcx), "abc xyz");
    vcx.dispatch_action(Redo);
    settle(vcx);
    assert_eq!(text(vcx), " xyz");
    vcx.dispatch_action(Undo);
    settle(vcx);
    assert_eq!(text(vcx), "abc xyz");

    // 3. Mixed typing + deletions -> Undo -> Redo.
    vcx.simulate_keystrokes("end");
    vcx.simulate_input("12");
    vcx.simulate_keystrokes("backspace backspace backspace");
    settle(vcx);
    assert_eq!(text(vcx), "abc xy");
    for _ in 0..4 {
        vcx.dispatch_action(Undo);
        settle(vcx);
    }
    assert_eq!(text(vcx), "abc xyz");
    vcx.dispatch_action(Redo);
    settle(vcx);
    assert_eq!(text(vcx), "abc xyz12");
    vcx.dispatch_action(Redo);
    settle(vcx);
    assert_eq!(text(vcx), "abc xy");

    // 4. Split editor same file: x\ny\nz\n -> 6x Ctrl+Z must undo monotonically.
    state.update(vcx, |s, cx| {
        s.open_file_tab(file(&proj.roots[0].id, "split.txt"), cx);
        s.run_side_command(SideCommand::SplitRight, cx);
    });
    wait_until(vcx, "split.txt loaded", |vcx| text(vcx).is_empty());
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);
    vcx.simulate_keystrokes("x enter y enter z enter");
    settle(vcx);
    assert_eq!(text(vcx), "x\ny\nz\n");
    for expected in ["x\ny\nz", "x\ny\n", "x\ny", "x\n", "x", ""] {
        vcx.dispatch_action(Undo);
        settle(vcx);
        assert_eq!(text(vcx), expected);
    }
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
