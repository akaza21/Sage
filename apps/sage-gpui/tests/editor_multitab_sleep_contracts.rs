use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};
use gpui_component::input::{Redo, Undo};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor};
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use sage_domain::resource::ResourceRef;
use sage_gpui::editor::diff_model::{MAX_DIFF_LINES, MAX_TEXT_DIFF_BYTES, PreparedDiff};
use sage_gpui::editor::{MAX_LIVE_CLEAN_VIEWS, SaveFile};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::{EDITOR_SLEEP_DELAY, WorkbenchView};
use sage_gpui::state::{EditorTabKind, WorkbenchState};
use sage_repo_state::RefreshReason;
use sage_test_support::TestTempDir;

mod editor_steps;
use editor_steps::{click, settle, wait_until};

struct Folder {
    project_id: String,
    root_id: String,
}

impl Folder {
    fn file(&self, rel: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: rel.into(),
        }
    }
}

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
}

fn init_app(cx: &mut TestAppContext, name: &str) -> (TestTempDir, BackendRuntime) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new(name);
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".to_owned(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();
    (base, rt)
}

fn open_shell<'a>(
    rt: &BackendRuntime,
    cx: &'a mut TestAppContext,
) -> (
    Entity<WorkbenchState>,
    Entity<WorkbenchView>,
    &'a mut VisualTestContext,
) {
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
    (state, shell, vcx)
}

fn make_folder(rt: &BackendRuntime, base: &Path, name: &str, files: usize) -> Folder {
    let path = base.join(name);
    fs::create_dir_all(&path).unwrap();
    for i in 0..files {
        let body = if i == 0 {
            "line\n".repeat(40)
        } else {
            format!("file {name}-{i}\n")
        };
        fs::write(path.join(format!("f{i}.txt")), body).unwrap();
    }
    let proj = rt.create_project(&path).unwrap().project.unwrap();
    Folder {
        project_id: proj.id.clone(),
        root_id: proj.roots[0].id.clone(),
    }
}

fn switch_folder(state: &Entity<WorkbenchState>, folder: &Folder, vcx: &mut VisualTestContext) {
    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&folder.project_id, cx);
        s.window_mode = Editor;
        cx.notify();
    });
    settle(vcx);
}

#[gpui::test]
fn multitab_lru_cursor_restore_and_editor_leave_sleep(cx: &mut TestAppContext) {
    let (base, rt) = init_app(cx, "sage-t2-lru");
    let folders: Vec<_> = (0..10)
        .map(|i| make_folder(&rt, &base, &format!("proj-{i}"), 6))
        .collect();
    let (state, shell, vcx) = open_shell(&rt, cx);
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());

    switch_folder(&state, &folders[0], vcx);
    state.update(vcx, |s, cx| s.open_file_tab(folders[0].file("f0.txt"), cx));
    wait_until(vcx, "f0 loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    let top_left = point(body.left() + px(80.0), body.top() + px(8.0));
    vcx.simulate_mouse_down(top_left, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(top_left, MouseButton::Left, Modifiers::default());
    settle(vcx);
    vcx.simulate_keystrokes("home down down down down down");
    settle(vcx);
    assert!(vcx.debug_bounds("code-tab-cursor-6-1").is_some());

    // Keep one dirty tab to verify LRU/sleep never drops unsaved edits.
    state.update(vcx, |s, cx| s.open_file_tab(folders[0].file("f1.txt"), cx));
    wait_until(vcx, "f1 loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    vcx.simulate_input("dirty ");
    settle(vcx);

    for folder in &folders {
        switch_folder(&state, folder, vcx);
        for i in 0..6 {
            let file = folder.file(&format!("f{i}.txt"));
            state.update(vcx, |s, cx| s.open_file_tab(file, cx));
            settle(vcx);
            let clean = editor_view.read_with(vcx, |e, cx| e.live_view_counts(cx).0);
            assert!(
                clean <= MAX_LIVE_CLEAN_VIEWS,
                "clean views {clean} > {MAX_LIVE_CLEAN_VIEWS}"
            );
        }
    }

    // Reactivate evicted f0.txt and verify cursor place persisted across eviction.
    switch_folder(&state, &folders[0], vcx);
    state.update(vcx, |s, cx| s.open_file_tab(folders[0].file("f0.txt"), cx));
    wait_until(vcx, "restored cursor at line 6", |vcx| {
        vcx.debug_bounds("code-tab-cursor-6-1").is_some()
    });

    // Leave Editor mode: warm during 30s grace, then asleep (0 clean, 1 dirty).
    state.update(vcx, |s, cx| s.set_window_mode(Agent, cx));
    vcx.executor().advance_clock(Duration::from_secs(5));
    settle(vcx);
    assert!(editor_view.read_with(vcx, |e, cx| e.live_view_counts(cx).0) > 0);
    vcx.executor().advance_clock(EDITOR_SLEEP_DELAY);
    settle(vcx);
    let (clean, dirty) = editor_view.read_with(vcx, |e, cx| e.live_view_counts(cx));
    assert_eq!((clean, dirty), (0, 1));

    // Return to Editor mode: only the active visible tab re-instantiates.
    state.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    settle(vcx);
    assert_eq!(
        editor_view.read_with(vcx, |e, cx| e.live_view_counts(cx).0),
        1
    );
}

#[gpui::test]
fn hidden_diff_tab_suppresses_git_reloads_until_shown(cx: &mut TestAppContext) {
    let (base, rt) = init_app(cx, "sage-t2-hidden-diff");
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("lib.rs"), "fn a() {}\n").unwrap();
    fs::write(repo.join("other.rs"), "fn other() {}\n").unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    fs::write(repo.join("lib.rs"), "fn b() {}\n").unwrap();

    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let res = |p: &str| ResourceRef {
        root_id: proj.roots[0].id.clone(),
        relative_path: p.into(),
    };
    rt.tokio_handle().block_on(
        rt.repo_state()
            .refresh_and_wait(&proj.id, RefreshReason::UserRefresh),
    );

    let (state, shell, vcx) = open_shell(&rt, cx);
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());
    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_diff_tab(res("lib.rs"), cx);
    });
    wait_until(vcx, "diff row rendered", |vcx| {
        vcx.debug_bounds("diff-uni-1").is_some()
    });
    assert_eq!(
        editor_view.read_with(vcx, |e, cx| e.diff_reload_count(cx)),
        1
    );
    let initial_rows = editor_view
        .read_with(vcx, |e, cx| e.active_diff_rows(cx))
        .unwrap();
    assert!(initial_rows.iter().any(|r| r.contains("fn b() {}")));

    state.update(vcx, |s, cx| s.open_file_tab(res("other.rs"), cx));
    settle(vcx);
    for step in 0..3 {
        fs::write(repo.join("lib.rs"), format!("fn b_{step}() {{}}\n")).unwrap();
        state.update(vcx, |s, cx| {
            if step == 2 {
                s.window_mode = Agent;
            }
            s.git_revision = s.git_revision.wrapping_add(1);
            s.handle_backend_event(
                BackendEvent::RepoStateChanged {
                    project_id: Some(proj.id.clone()),
                },
                cx,
            );
        });
        settle(vcx);
        assert_eq!(
            editor_view.read_with(vcx, |e, cx| e.diff_reload_count(cx)),
            1
        );
    }

    state.update(vcx, |s, cx| {
        s.window_mode = Editor;
        s.open_diff_tab(res("lib.rs"), cx);
    });
    wait_until(vcx, "reloaded diff content matches latest edit", |vcx| {
        editor_view.read_with(vcx, |e, cx| {
            e.active_diff_rows(cx)
                .is_some_and(|rows| rows.iter().any(|r| r.contains("fn b_2() {}")))
        })
    });
    assert_eq!(
        editor_view.read_with(vcx, |e, cx| e.diff_reload_count(cx)),
        2
    );
    let latest_rows = editor_view
        .read_with(vcx, |e, cx| e.active_diff_rows(cx))
        .unwrap();
    assert!(latest_rows.iter().all(|r| !r.contains("fn b() {}")));
}

#[gpui::test]
fn diff_tab_renders_when_side_by_side_toggled_mid_load(cx: &mut TestAppContext) {
    let (base, rt) = init_app(cx, "sage-set1-diff-race");
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("lib.rs"), "fn before() {}\n").unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    fs::write(repo.join("lib.rs"), "fn after_race() {}\n").unwrap();

    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let res = ResourceRef {
        root_id: proj.roots[0].id.clone(),
        relative_path: "lib.rs".into(),
    };
    rt.tokio_handle().block_on(
        rt.repo_state()
            .refresh_and_wait(&proj.id, RefreshReason::UserRefresh),
    );
    let (state, shell, vcx) = open_shell(&rt, cx);
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());

    // Open diff tab, mount DiffTabView (starting reload() with unified layout), then toggle
    // side-by-side immediately mid-load before background diff loading lands.
    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_diff_tab(res, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    state.update(vcx, |s, cx| {
        s.save_editor_setting("diffEditor.renderSideBySide", serde_json::json!(true), cx);
    });

    wait_until(vcx, "diff prepared after mid-load toggle", |vcx| {
        vcx.debug_bounds("diff-sbs-0").is_some()
            && editor_view.read_with(vcx, |e, cx| {
                e.active_diff_rows(cx)
                    .is_some_and(|rows| rows.iter().any(|r| r.contains("fn after_race() {}")))
            })
    });
    assert!(
        vcx.debug_bounds("diff-sbs-0").is_some(),
        "side-by-side split view must render instead of staying blank"
    );
}

#[gpui::test]
fn undo_and_redo_survive_clean_view_eviction_and_sleep(cx: &mut TestAppContext) {
    let (base, rt) = init_app(cx, "sage-set6-undo-evict");
    let folder = make_folder(&rt, &base, "proj", 14);
    let (state, shell, vcx) = open_shell(&rt, cx);
    let editor_view = shell.read_with(vcx, |s, _| s.editor_view().clone());
    switch_folder(&state, &folder, vcx);

    state.update(vcx, |s, cx| s.open_file_tab(folder.file("f0.txt"), cx));
    wait_until(vcx, "f0 loaded", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    let top_left = point(body.left() + px(80.0), body.top() + px(8.0));
    vcx.simulate_mouse_down(top_left, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(top_left, MouseButton::Left, Modifiers::default());
    settle(vcx);
    vcx.simulate_keystrokes("home");
    settle(vcx);
    vcx.simulate_input("typed_first ");
    settle(vcx);

    vcx.dispatch_action(SaveFile);
    wait_until(vcx, "f0 saved clean", |vcx| {
        state.read_with(vcx, |s, _| {
            !s.editor_tabs
                .iter()
                .any(|t| matches!(t.kind, EditorTabKind::File { dirty: true, .. }))
        })
    });

    // Evict f0.txt via LRU budget, then sleep all views on Agent mode.
    for i in 1..14 {
        state.update(vcx, |s, cx| {
            s.open_file_tab(folder.file(&format!("f{i}.txt")), cx)
        });
        settle(vcx);
    }
    state.update(vcx, |s, cx| s.set_window_mode(Agent, cx));
    vcx.executor()
        .advance_clock(EDITOR_SLEEP_DELAY + Duration::from_secs(1));
    settle(vcx);
    assert_eq!(
        editor_view.read_with(vcx, |e, cx| e.live_view_counts(cx)),
        (0, 0)
    );

    // Return to Editor and re-open f0.txt, then Ctrl+Z / Undo and Redo.
    state.update(vcx, |s, cx| {
        s.set_window_mode(Editor, cx);
        s.open_file_tab(folder.file("f0.txt"), cx);
    });
    wait_until(vcx, "f0 rematerialized", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let restored = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert!(restored.starts_with("typed_first line\n"));

    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);
    vcx.dispatch_action(Undo);
    settle(vcx);
    let after_undo = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert!(
        after_undo.starts_with("line\n"),
        "expected undo after eviction to revert edit, got: {after_undo:?}"
    );
    let dirty_after_undo = state.read_with(vcx, |s, _| {
        s.editor_tabs
            .iter()
            .any(|t| matches!(t.kind, EditorTabKind::File { dirty: true, .. }))
    });
    assert!(dirty_after_undo);

    vcx.dispatch_action(Redo);
    settle(vcx);
    let after_redo = editor_view.read_with(vcx, |e, cx| e.active_code_text(cx).unwrap());
    assert!(after_redo.starts_with("typed_first line\n"));
}

#[gpui::test]
fn diff_bounds_minified_line_fold_cap_and_line_height(cx: &mut TestAppContext) {
    let big = "a".repeat(MAX_TEXT_DIFF_BYTES + 128);
    let skipped = PreparedDiff::from_texts(&big, &big, MAX_DIFF_LINES);
    assert_eq!(skipped.rows.len(), 1);
    assert!(!skipped.hit_cap);

    let lines: Vec<DiffLine> = (1..=15_000)
        .map(|n| DiffLine {
            kind: if n == 1 { "added" } else { "context" }.into(),
            old_line: (n != 1).then_some(n),
            new_line: Some(n),
            text: format!("line {n}"),
        })
        .collect();
    let diff = FileDiff {
        resource: ResourceRef {
            root_id: "r".into(),
            relative_path: "big.rs".into(),
        },
        hunks: vec![DiffHunk {
            header: "@@ -1,15000 +1,15000 @@".into(),
            lines,
        }],
        binary: false,
        truncated: false,
    };
    let folded = PreparedDiff::build_folded(&diff, false, MAX_DIFF_LINES, &BTreeSet::new());
    assert!(!folded.hit_cap);
    let prepared = PreparedDiff::build_folded(&diff, false, MAX_DIFF_LINES, &BTreeSet::from([5]));
    assert!(prepared.hit_cap);
    assert!(prepared.rows.len() <= MAX_DIFF_LINES + 4);

    let (base, rt) = init_app(cx, "sage-t2-diff-bounds");
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("bundle.js"), "var a=1;\n").unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    fs::write(repo.join("bundle.js"), "x".repeat(5 * 1024 * 1024)).unwrap();

    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let res = ResourceRef {
        root_id: proj.roots[0].id.clone(),
        relative_path: "bundle.js".into(),
    };
    rt.tokio_handle().block_on(
        rt.repo_state()
            .refresh_and_wait(&proj.id, RefreshReason::UserRefresh),
    );
    let (state, _, vcx) = open_shell(&rt, cx);
    state.update(vcx, |s, cx| {
        s.create_chat_in_project(&proj.id, cx);
        s.open_diff_tab(res, cx);
    });
    wait_until(vcx, "minified diff row", |vcx| {
        vcx.debug_bounds("diff-uni-1").is_some()
    });
    let default_bounds = vcx.debug_bounds("diff-uni-1").unwrap();
    assert!(f32::from(default_bounds.size.width) < 30_000.0);

    state.update(vcx, |s, cx| {
        s.save_editor_setting("editor.lineHeight", serde_json::json!("1.8"), cx);
    });
    settle(vcx);
    let tall_bounds = vcx.debug_bounds("diff-uni-1").unwrap();
    assert!(tall_bounds.size.height > default_bounds.size.height);

    // 4) Load next 500 lines button on >2,000-line diff
    let big_src: String = (1..=1_100).map(|n| format!("let x{n} = {n};\n")).collect();
    fs::write(repo.join("big.rs"), &big_src).unwrap();
    git(&repo, &["add", "big.rs"]);
    git(&repo, &["commit", "-m", "big"]);
    fs::write(
        repo.join("big.rs"),
        (1..=1_100)
            .map(|n| format!("let y{n} = {n};\n"))
            .collect::<String>(),
    )
    .unwrap();
    rt.tokio_handle().block_on(
        rt.repo_state()
            .refresh_and_wait(&proj.id, RefreshReason::UserRefresh),
    );
    let big_res = ResourceRef {
        root_id: proj.roots[0].id.clone(),
        relative_path: "big.rs".into(),
    };
    state.update(vcx, |s, cx| s.open_diff_tab(big_res, cx));
    wait_until(vcx, "load more button", |vcx| {
        vcx.debug_bounds("diff-load-more").is_some()
    });
    click(vcx, "diff-load-more");
    wait_until(vcx, "load more completes remaining lines", |vcx| {
        vcx.debug_bounds("diff-load-more").is_none()
    });
}
