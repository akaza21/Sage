use std::{collections::BTreeMap, fs, path::Path, process::Command, time::Duration};

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use gpui_component::input::{Redo, Undo};
use sage_domain::{
    chat::WorkbenchWindowMode::{Agent, Editor},
    resource::ResourceRef,
};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{EditorTabKind, WorkbenchState};
use sage_gpui_editor::editor::{EditorView, MAX_LIVE_CLEAN_VIEWS, SaveFile};
use sage_gpui_shell::shell::{EDITOR_SLEEP_DELAY, WorkbenchView};

use crate::editor_steps::{click, settle, wait_until};

type St = Entity<WorkbenchState>;
type Ev = Entity<EditorView>;

fn res(r: &str, p: &str) -> ResourceRef {
    ResourceRef {
        root_id: r.into(),
        relative_path: p.into(),
    }
}
fn git(repo: &Path, args: &[&str]) {
    let s = Command::new("git").current_dir(repo).args(args).status();
    assert!(s.unwrap().success());
}
fn refresh(rt: &BackendRuntime, pid: &str) {
    let r = sage_repo_state::RefreshReason::UserRefresh;
    rt.tokio_handle()
        .block_on(rt.repo_state().refresh_and_wait(pid, r));
}

type InitRt = (sage_test_support::TestTempDir, BackendRuntime);

fn init_rt(cx: &mut TestAppContext, name: &str, extra: &[&str]) -> InitRt {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = sage_test_support::TestTempDir::new(name);
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let mut cfg = BTreeMap::from([("workbench.startupEditor".into(), "none".into())]);
    for &k in extra {
        cfg.insert(k.into(), true.into());
    }
    rt.settings().set_editor_settings(&cfg).unwrap();
    (base, rt)
}

fn open_win<'a>(
    cx: &'a mut TestAppContext,
    rt: &BackendRuntime,
) -> (St, Ev, &'a mut VisualTestContext) {
    let st = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = st.clone();
    let (shell, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(shown, w, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    settle(vcx);
    let ev = shell.read_with(vcx, |s, _| s.editor_view().clone());
    (st, ev, vcx)
}

fn mk_dir(rt: &BackendRuntime, base: &Path, name: &str, files: usize) -> (String, String) {
    let dir = base.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("f0.txt"), "line_0123456789abcdef\n".repeat(600)).unwrap();
    for i in 1..files {
        fs::write(dir.join(format!("f{i}.txt")), format!("file {name}-{i}\n")).unwrap();
    }
    let p = rt.create_project(&dir).unwrap().project.unwrap();
    (p.id, p.roots[0].id.clone())
}

fn init_git(
    rt: &BackendRuntime,
    base: &Path,
    c: &[(&str, &str)],
    m: &[(&str, &str)],
) -> (std::path::PathBuf, String, String) {
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    for (p, body) in c {
        fs::write(repo.join(p), body).unwrap();
    }
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    for (p, body) in m {
        fs::write(repo.join(p), body).unwrap();
    }
    let p = rt.create_project(&repo).unwrap().project.unwrap();
    refresh(rt, &p.id);
    (repo, p.id, p.roots[0].id.clone())
}

fn wb(v: &mut VisualTestContext, id: &'static str) {
    wait_until(v, id, |v| v.debug_bounds(id).is_some());
}
fn wb_click(v: &mut VisualTestContext, id: &'static str) {
    wb(v, id);
    click(v, id);
}
fn tab_f(s: &St, v: &mut VisualTestContext, r: ResourceRef) {
    s.update(v, |s, cx| s.open_file_tab(r, cx));
}
fn open_f(s: &St, v: &mut VisualTestContext, r: ResourceRef) {
    tab_f(s, v, r);
    wb(v, "code-tab-editor-body");
}
fn act<A: gpui::Action>(v: &mut VisualTestContext, a: A) {
    v.dispatch_action(a);
    settle(v);
}
fn open_d(s: &St, v: &mut VisualTestContext, r: ResourceRef) {
    s.update(v, |s, cx| s.open_diff_tab(r, cx));
}
fn chat(s: &St, v: &mut VisualTestContext, pid: &str) {
    s.update(v, |s, cx| s.create_chat_in_project(pid, cx));
}
fn repo_ev(s: &St, v: &mut VisualTestContext, pid: &str) {
    let ev = BackendEvent::RepoStateChanged {
        project_id: Some(pid.into()),
    };
    s.update(v, |s, cx| {
        s.git_revision = s.git_revision.wrapping_add(1);
        s.handle_backend_event(ev, cx);
    });
}
fn text(ev: &Ev, v: &VisualTestContext) -> String {
    ev.read_with(v, |e, cx| e.active_code_text(cx).unwrap())
}
fn diff_has(ev: &Ev, v: &VisualTestContext, pat: &str) -> bool {
    ev.read_with(v, |e, cx| {
        e.active_diff_rows(cx)
            .is_some_and(|r| r.iter().any(|l| l.contains(pat)))
    })
}
fn wait_txt(ev: &Ev, v: &mut VisualTestContext, w: &str, mut f: impl FnMut(&str) -> bool) {
    wait_until(v, w, |v| {
        ev.read_with(v, |e, cx| e.active_code_text(cx).is_some_and(|t| f(&t)))
    });
}
fn has_dirty(s: &St, v: &VisualTestContext) -> bool {
    s.read_with(v, |s, _| {
        s.editor_tabs
            .iter()
            .any(|t| matches!(t.kind, EditorTabKind::File { dirty: true, .. }))
    })
}
fn save_clean(s: &St, v: &mut VisualTestContext) {
    v.dispatch_action(SaveFile);
    wait_until(v, "clean", |v| !has_dirty(s, v));
}
fn sleep_agent(s: &St, v: &mut VisualTestContext, dur: Duration) {
    s.update(v, |s, cx| s.set_window_mode(Agent, cx));
    v.executor().advance_clock(dur);
    settle(v);
}
fn sleep_full(s: &St, v: &mut VisualTestContext) {
    sleep_agent(s, v, EDITOR_SLEEP_DELAY + Duration::from_secs(1));
}
fn top_left(v: &mut VisualTestContext, keys: &str) {
    let b = v.debug_bounds("code-tab-editor-body").unwrap();
    let p = gpui::point(b.left() + gpui::px(80.0), b.top() + gpui::px(8.0));
    v.simulate_click(p, gpui::Modifiers::default());
    settle(v);
    v.simulate_keystrokes(keys);
    settle(v);
}

#[gpui::test]
fn multitab_lru_cursor_restore_and_editor_leave_sleep(cx: &mut TestAppContext) {
    let (base, rt) = init_rt(cx, "sage-t2-lru", &[]);
    let folders: Vec<_> = (0..10)
        .map(|i| mk_dir(&rt, &base, &format!("proj-{i}"), 6))
        .collect();
    let (st, ev, vcx) = open_win(cx, &rt);
    let counts = |v: &VisualTestContext| ev.read_with(v, |e, cx| e.live_view_counts(cx));
    let switch = |pid: &str, v: &mut VisualTestContext| {
        st.update(v, |s, cx| {
            s.create_chat_in_project(pid, cx);
            s.window_mode = Editor;
            cx.notify();
        });
        settle(v);
    };
    switch(&folders[0].0, vcx);
    open_f(&st, vcx, res(&folders[0].1, "f0.txt"));
    top_left(vcx, "home down down down down down");
    assert!(vcx.debug_bounds("code-tab-cursor-6-1").is_some());
    // Keep one dirty tab to verify LRU/sleep never drops unsaved edits.
    open_f(&st, vcx, res(&folders[0].1, "f1.txt"));
    click(vcx, "code-tab-editor-body");
    vcx.simulate_input("dirty ");
    settle(vcx);
    for (pid, rid) in &folders {
        switch(pid, vcx);
        for i in 0..6 {
            tab_f(&st, vcx, res(rid, &format!("f{i}.txt")));
            settle(vcx);
            assert!(counts(vcx).0 <= MAX_LIVE_CLEAN_VIEWS);
        }
    }
    // Reactivate evicted f0.txt and verify cursor place persisted across eviction.
    switch(&folders[0].0, vcx);
    open_f(&st, vcx, res(&folders[0].1, "f0.txt"));
    wb(vcx, "code-tab-cursor-6-1");
    // Leave Editor mode: warm during 30s grace, then asleep (0 clean, 1 dirty).
    sleep_agent(&st, vcx, Duration::from_secs(5));
    assert!(counts(vcx).0 > 0);
    vcx.executor().advance_clock(EDITOR_SLEEP_DELAY);
    settle(vcx);
    assert_eq!(counts(vcx), (0, 1));
    // Return to Editor mode: only the active visible tab re-instantiates.
    st.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    settle(vcx);
    assert_eq!(counts(vcx).0, 1);
}

#[gpui::test]
fn hidden_diff_tab_suppresses_git_reloads_until_shown(cx: &mut TestAppContext) {
    let (base, rt) = init_rt(cx, "sage-t2-hidden-diff", &[]);
    let c = [("lib.rs", "fn a() {}\n"), ("other.rs", "fn other() {}\n")];
    let (repo, pid, rid) = init_git(&rt, &base, &c, &[("lib.rs", "fn b() {}\n")]);
    let (st, ev, vcx) = open_win(cx, &rt);
    let reloads = |v: &VisualTestContext| ev.read_with(v, |e, cx| e.diff_reload_count(cx));
    chat(&st, vcx, &pid);
    open_d(&st, vcx, res(&rid, "lib.rs"));
    wb(vcx, "diff-uni-1");
    assert!(reloads(vcx) == 1 && diff_has(&ev, vcx, "fn b() {}"));
    st.update(vcx, |s, cx| s.open_file_tab(res(&rid, "other.rs"), cx));
    settle(vcx);
    for step in 0..3 {
        fs::write(repo.join("lib.rs"), format!("fn b_{step}() {{}}\n")).unwrap();
        if step == 2 {
            st.update(vcx, |s, _| s.window_mode = Agent);
        }
        repo_ev(&st, vcx, &pid);
        settle(vcx);
        assert_eq!(reloads(vcx), 1);
    }
    st.update(vcx, |s, cx| {
        s.window_mode = Editor;
        s.open_diff_tab(res(&rid, "lib.rs"), cx);
    });
    wait_until(vcx, "latest diff", |v| diff_has(&ev, v, "fn b_2() {}"));
    assert!(reloads(vcx) == 2 && !diff_has(&ev, vcx, "fn b() {}"));
}

#[gpui::test]
fn diff_tab_renders_when_side_by_side_toggled_mid_load(cx: &mut TestAppContext) {
    let (base, rt) = init_rt(cx, "sage-set1-diff-race", &[]);
    let (c, m) = (
        [("lib.rs", "fn before() {}\n")],
        [("lib.rs", "fn after_race() {}\n")],
    );
    let (_, pid, rid) = init_git(&rt, &base, &c, &m);
    let (st, ev, vcx) = open_win(cx, &rt);
    // Open diff tab, mount DiffTabView (starting reload() with unified layout), then toggle side-by-side mid-load.
    chat(&st, vcx, &pid);
    open_d(&st, vcx, res(&rid, "lib.rs"));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    st.update(vcx, |s, cx| {
        s.save_editor_setting("diffEditor.renderSideBySide", serde_json::json!(true), cx)
    });
    wait_until(vcx, "sbs mid-load", |v| {
        v.debug_bounds("diff-sbs-0").is_some() && diff_has(&ev, v, "fn after_race() {}")
    });
    assert!(vcx.debug_bounds("diff-sbs-0").is_some());
}

#[gpui::test]
fn undo_and_redo_survive_clean_view_eviction_and_sleep(cx: &mut TestAppContext) {
    let (base, rt) = init_rt(cx, "sage-set6-undo-evict", &[]);
    let (pid, rid) = mk_dir(&rt, &base, "proj", 14);
    let (st, ev, vcx) = open_win(cx, &rt);
    st.update(vcx, |s, cx| {
        s.create_chat_in_project(&pid, cx);
        s.window_mode = Editor;
    });
    open_f(&st, vcx, res(&rid, "f0.txt"));
    top_left(vcx, "home");
    vcx.simulate_input("typed_first ");
    settle(vcx);
    save_clean(&st, vcx);
    // Evict f0.txt via LRU budget, then sleep all views on Agent mode.
    for i in 1..14 {
        tab_f(&st, vcx, res(&rid, &format!("f{i}.txt")));
        settle(vcx);
    }
    sleep_full(&st, vcx);
    assert_eq!(ev.read_with(vcx, |e, cx| e.live_view_counts(cx)), (0, 0));
    // Return to Editor and re-open f0.txt, then Ctrl+Z / Undo and Redo.
    st.update(vcx, |s, cx| {
        s.set_window_mode(Editor, cx);
        s.open_file_tab(res(&rid, "f0.txt"), cx);
    });
    wb(vcx, "code-tab-editor-body");
    assert!(text(&ev, vcx).starts_with("typed_first line_0123456789abcdef\n"));
    click(vcx, "code-tab-editor-body");
    act(vcx, Undo);
    assert!(text(&ev, vcx).starts_with("line_0123456789abcdef\n"));
    assert!(has_dirty(&st, vcx));
    act(vcx, Redo);
    assert!(text(&ev, vcx).starts_with("typed_first line_0123456789abcdef\n"));
}

#[gpui::test]
fn format_on_save_and_large_file_undo_validation_across_sleep(cx: &mut TestAppContext) {
    let extra = ["files.trimTrailingWhitespace", "files.insertFinalNewline"];
    let (base, rt) = init_rt(cx, "sage-ed4-ed5-sleep", &extra);
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("fmt.txt"), "start\n").unwrap();
    let big_text = "0123456789abcdef\n".repeat(150_000); // ~2.55 MiB (> 2 MiB)
    let big_path = repo.join("big.txt");
    fs::write(&big_path, &big_text).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let rid = proj.roots[0].id.clone();
    let (st, ev, vcx) = open_win(cx, &rt);
    // 1. ED-5: format-on-save keeps undo history across save & sleep.
    chat(&st, vcx, &proj.id);
    open_f(&st, vcx, res(&rid, "fmt.txt"));
    click(vcx, "code-tab-editor-body");
    vcx.simulate_keystrokes("end");
    vcx.simulate_input("   ");
    settle(vcx);
    save_clean(&st, vcx);
    sleep_full(&st, vcx);
    st.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    wb(vcx, "code-tab-editor-body");
    click(vcx, "code-tab-editor-body");
    for exp in ["start\n   ", "start\n"] {
        act(vcx, Undo);
        assert_eq!(text(&ev, vcx), exp);
    }
    // 2. ED-4: > 2 MiB exact hash detects 1-byte mid-file external edit after sleep.
    tab_f(&st, vcx, res(&rid, "big.txt"));
    wait_txt(&ev, vcx, "big loaded", |t| t.len() == big_text.len());
    top_left(vcx, "home");
    vcx.simulate_input("Z");
    settle(vcx);
    assert!(text(&ev, vcx).starts_with("Z0123"));
    save_clean(&st, vcx);
    sleep_full(&st, vcx);
    // External same-len, same-line-count edit at ~1 MiB (outside start/middle/end windows).
    let mut disk = fs::read(&big_path).unwrap();
    disk[1024 * 1024] = b'X';
    fs::write(&big_path, &disk).unwrap();
    st.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    wait_txt(&ev, vcx, "big reloaded", |t| {
        t.as_bytes().get(1024 * 1024) == Some(&b'X')
    });
    click(vcx, "code-tab-editor-body");
    act(vcx, Undo);
    assert!(text(&ev, vcx).starts_with("Z0123"));
}

#[gpui::test]
fn deleted_file_and_staged_diff_place_survive_sleep(cx: &mut TestAppContext) {
    let (base, rt) = init_rt(cx, "sage-deleted-and-diffplace-sleep", &[]);
    let c = [
        ("gone.txt", "keep this text\n"),
        ("diffed.rs", "fn old() {}\n"),
    ];
    let (repo, pid, rid) = init_git(&rt, &base, &c, &[]);
    fs::write(repo.join("diffed.rs"), "fn staged_v() {}\n").unwrap();
    git(&repo, &["add", "diffed.rs"]);
    fs::write(repo.join("diffed.rs"), "fn unstaged_v() {}\n").unwrap();
    refresh(&rt, &pid);
    let (st, ev, vcx) = open_win(cx, &rt);
    // 1. Deleted file must survive 30s sleep with text & Write File Again banner.
    chat(&st, vcx, &pid);
    open_f(&st, vcx, res(&rid, "gone.txt"));
    fs::remove_file(repo.join("gone.txt")).unwrap();
    repo_ev(&st, vcx, &pid);
    wb(vcx, "code-write-again");
    // 2. Staged diff with side-by-side toggled must restore scope & split_mode after sleep.
    open_d(&st, vcx, res(&rid, "diffed.rs"));
    wb_click(vcx, "diff-sc-stg");
    wait_until(vcx, "staged", |v| diff_has(&ev, v, "staged_v"));
    click(vcx, "diff-side-by-side");
    wb(vcx, "diff-sbs-0");
    sleep_full(&st, vcx);
    assert_eq!(ev.read_with(vcx, |e, cx| e.live_view_counts(cx)), (0, 1));
    st.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    let sbs = |v: &mut VisualTestContext| {
        v.debug_bounds("diff-sbs-0").is_some() && v.debug_bounds("diff-unstage").is_some()
    };
    wait_until(vcx, "staged sbs restored", |v| {
        sbs(v) && diff_has(&ev, v, "staged_v") && !diff_has(&ev, v, "unstaged_v")
    });
    st.update(vcx, |s, cx| s.open_file_tab(res(&rid, "gone.txt"), cx));
    wb(vcx, "code-write-again");
    wait_txt(&ev, vcx, "deleted text kept", |t| t == "keep this text\n");
    click(vcx, "code-write-again");
    let gone = repo.join("gone.txt");
    wait_until(vcx, "restored", |_| {
        fs::read_to_string(&gone).ok().as_deref() == Some("keep this text\n")
    });
}

#[gpui::test]
fn diff_bounds_minified_line_fold_cap_and_line_height(cx: &mut TestAppContext) {
    use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
    use sage_gpui_editor::editor::diff_model::{
        MAX_DIFF_LINES as CAP, MAX_TEXT_DIFF_BYTES, PreparedDiff,
    };
    let mut bset = std::collections::BTreeSet::new();
    let big = "a".repeat(MAX_TEXT_DIFF_BYTES + 128);
    let skipped = PreparedDiff::from_texts(&big, &big, CAP);
    assert_eq!((skipped.rows.len(), skipped.hit_cap), (1, false));
    let lines = (1..=15_000)
        .map(|n| DiffLine {
            kind: if n == 1 { "added" } else { "context" }.into(),
            old_line: (n != 1).then_some(n),
            new_line: Some(n),
            text: format!("line {n}"),
        })
        .collect();
    let diff = FileDiff {
        resource: res("r", "big.rs"),
        hunks: vec![DiffHunk {
            header: "@@ -1,15000 +1,15000 @@".into(),
            lines,
        }],
        binary: false,
        truncated: false,
    };
    assert!(!PreparedDiff::build_folded(&diff, false, CAP, &bset).hit_cap);
    bset.insert(5);
    let prepared = PreparedDiff::build_folded(&diff, false, CAP, &bset);
    assert!(prepared.hit_cap && prepared.rows.len() <= CAP + 4);
    let (base, rt) = init_rt(cx, "sage-t2-diff-bounds", &[]);
    let big_js = "x".repeat(5 * 1024 * 1024);
    let (c, m) = (
        [("bundle.js", "var a=1;\n")],
        [("bundle.js", big_js.as_str())],
    );
    let (repo, pid, rid) = init_git(&rt, &base, &c, &m);
    let (st, _, vcx) = open_win(cx, &rt);
    chat(&st, vcx, &pid);
    open_d(&st, vcx, res(&rid, "bundle.js"));
    wb(vcx, "diff-uni-1");
    let default_bounds = vcx.debug_bounds("diff-uni-1").unwrap();
    assert!(f32::from(default_bounds.size.width) < 30_000.0);
    st.update(vcx, |s, cx| {
        s.save_editor_setting("editor.lineHeight", serde_json::json!("1.8"), cx)
    });
    settle(vcx);
    assert!(vcx.debug_bounds("diff-uni-1").unwrap().size.height > default_bounds.size.height);
    // 4) Load next 500 lines button on >2,000-line diff
    let mk = |p| {
        (1..=1_100)
            .map(|n| format!("let {p}{n} = {n};\n"))
            .collect::<String>()
    };
    fs::write(repo.join("big.rs"), mk("x")).unwrap();
    git(&repo, &["add", "big.rs"]);
    git(&repo, &["commit", "-m", "big"]);
    fs::write(repo.join("big.rs"), mk("y")).unwrap();
    refresh(&rt, &pid);
    open_d(&st, vcx, res(&rid, "big.rs"));
    wb_click(vcx, "diff-load-more");
    wait_until(vcx, "diff-load-more", |v| {
        v.debug_bounds("diff-load-more").is_none()
    });
}
