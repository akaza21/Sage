//! PR-06 contracts for the shared directory tree cache and the unified diff renderer.
//!
//! Contracts locked in:
//! 1. `DirTreeCache` lists a real workspace (skipping `node_modules` / root `target`), expands and
//!    collapses folders, re-expanding refreshes the visible expanded subtree, a refresh prunes
//!    folders deleted on disk, and a project reset drops every row of the previous project.
//! 2. The Agent Files tree and the Editor Explorer both run that lifecycle in the rendered app:
//!    expand, prune a deleted folder on re-expand, and reset on project switch.
//! 3. `PreparedDiff::from_texts` maps Artifact rows onto exact `(side, line)` comment targets, and
//!    the shared inline comment box (Editor Diff tab) and `attach_line_comment` (both hosts)
//!    attach a `Comment · <file>:<line>` chip whose payload is `<path>:<line>\n<body>`.
//! 4. At a narrow `946x1040` window the Agent right-pane Changes diff keeps the inline comment
//!    box's `Comment` button inside the viewport while long lines and long typed text widen the
//!    content (`PR06-LIVE-P2`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{
    AppContext as _, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement as _, ScrollDelta, ScrollEvent, Styled as _, TestAppContext, VisualTestContext,
    div, point, px,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;
use sage_domain::resource::ResourceRef;
use sage_gpui::editor::diff_model::{DiffSide, PreparedDiff};
use sage_gpui::editor::diff_surface::{CommentDestination, attach_line_comment};
use sage_gpui::editor::dir_tree::{DirTreeCache, RootErrorPolicy};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{EditorTabKind, RightPaneLens, SideCommand, WorkbenchState};
use uuid::Uuid;

struct Fixture {
    base: PathBuf,
    repo_a: PathBuf,
    proj_a: ProjectSummary,
    proj_b: ProjectSummary,
    state: Entity<WorkbenchState>,
}

fn fixture(cx: &mut TestAppContext, mode: WorkbenchWindowMode) -> Fixture {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-pr06-{}", Uuid::new_v4()));
    let (repo_a, repo_b) = (base.join("repo-a"), base.join("repo-b"));
    for dir in ["src/nested", "node_modules/pkg", "target/debug"] {
        fs::create_dir_all(repo_a.join(dir)).unwrap();
    }
    fs::create_dir_all(&repo_b).unwrap();
    fs::write(repo_a.join("README.md"), "# a\n").unwrap();
    fs::write(repo_a.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    fs::write(repo_a.join("src/nested/deep.rs"), "fn deep() {}\n").unwrap();
    fs::write(repo_b.join("b_only.txt"), "b\n").unwrap();
    git(&repo_a, &["init", "-b", "main"]);
    git(&repo_a, &["config", "core.autocrlf", "false"]);
    git(&repo_a, &["config", "user.name", "Sage Contract"]);
    git(&repo_a, &["config", "user.email", "contracts@sage.local"]);
    git(&repo_a, &["add", "README.md", "src"]);
    git(&repo_a, &["commit", "-m", "seed"]);
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let proj_b = rt.create_project(&repo_b).unwrap().project.unwrap();
    let proj_a = rt.create_project(&repo_a).unwrap().project.unwrap();
    let chat = rt.create_chat(&proj_a.id).unwrap();
    let active = proj_a.clone();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = mode;
        s.active_project = Some(active);
        s.active_chat_id = Some(chat);
        s.sidebar_collapsed = mode == WorkbenchWindowMode::Agent;
        s
    });
    Fixture {
        base,
        repo_a,
        proj_a,
        proj_b,
        state,
    }
}

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {args:?} failed");
}

struct TreeHost {
    tree: DirTreeCache,
}

impl gpui::Render for TreeHost {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

fn host_tree(host: &mut TreeHost) -> &mut DirTreeCache {
    &mut host.tree
}

fn visible_paths(host: &Entity<TreeHost>, root_id: &str, cx: &mut TestAppContext) -> Vec<String> {
    host.read_with(cx, |h, _| {
        let (mut rows, mut capped) = (Vec::new(), false);
        h.tree.collect_rows(root_id, &mut rows, &mut capped);
        let mut paths: Vec<String> = rows
            .into_iter()
            .map(|r| r.entry.resource.relative_path)
            .collect();
        paths.sort();
        paths
    })
}

#[gpui::test]
fn dir_tree_cache_expands_prunes_deleted_folders_and_resets_on_project_switch(
    cx: &mut TestAppContext,
) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    let (root_a, pid_a) = (fx.proj_a.roots[0].id.clone(), fx.proj_a.id.clone());
    let runtime = fx.state.read_with(cx, |s, _| s.runtime.clone());
    let host = cx.new(|_| TreeHost {
        tree: DirTreeCache::new(RootErrorPolicy::ClearOnAnyListing),
    });
    let state = fx.state.clone();
    host.update(cx, |h, cx| {
        h.tree.reset(Some(pid_a.clone()));
        h.tree.load_roots(&state, &[], host_tree, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        visible_paths(&host, &root_a, cx),
        ["README.md", "src"],
        "root listing skips node_modules and root target"
    );

    let toggle = |rel: &str, cx: &mut TestAppContext| {
        let target = Some((pid_a.clone(), runtime.clone()));
        let key = (root_a.clone(), rel.to_owned());
        host.update(cx, |h, cx| h.tree.toggle_dir(key, target, host_tree, cx));
        cx.run_until_parked();
    };
    toggle("src", cx);
    toggle("src/nested", cx);
    assert_eq!(
        visible_paths(&host, &root_a, cx),
        [
            "README.md",
            "src",
            "src/lib.rs",
            "src/nested",
            "src/nested/deep.rs"
        ]
    );
    toggle("src", cx);
    assert_eq!(visible_paths(&host, &root_a, cx), ["README.md", "src"]);
    assert!(host.read_with(cx, |h, _| h.tree.is_expanded(&root_a, "src/nested")));

    // Re-expanding refreshes the visible expanded subtree; a refresh prunes deleted folders.
    fs::write(fx.repo_a.join("src/nested/new.rs"), "\n").unwrap();
    toggle("src", cx);
    assert!(visible_paths(&host, &root_a, cx).contains(&"src/nested/new.rs".to_owned()));
    fs::remove_dir_all(fx.repo_a.join("src/nested")).unwrap();
    host.update(cx, |h, cx| h.tree.load_roots(&state, &[], host_tree, cx));
    cx.run_until_parked();
    assert_eq!(
        visible_paths(&host, &root_a, cx),
        ["README.md", "src", "src/lib.rs"]
    );
    assert!(!host.read_with(cx, |h, _| h.tree.is_expanded(&root_a, "src/nested")));

    // Project switch: reset drops project A rows; the reload lists only project B.
    let proj_b = fx.proj_b.clone();
    fx.state
        .update(cx, |s, _| s.active_project = Some(proj_b.clone()));
    host.update(cx, |h, cx| {
        h.tree.reset(Some(proj_b.id.clone()));
        h.tree.load_roots(&state, &[], host_tree, cx);
    });
    assert!(host.read_with(cx, |h, _| h.tree.is_empty()));
    cx.run_until_parked();
    assert!(visible_paths(&host, &root_a, cx).is_empty());
    assert_eq!(
        visible_paths(&host, &proj_b.roots[0].id, cx),
        ["b_only.txt"]
    );
    let _ = fs::remove_dir_all(fx.base);
}

struct ShellHost(Entity<WorkbenchView>, (f32, f32));

impl gpui::Render for ShellHost {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let (w, h) = self.1;
        div().w(px(w)).h(px(h)).child(self.0.clone())
    }
}

fn draw_settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to render"));
    vcx.simulate_click(b.center(), Modifiers::default());
    draw_settle(vcx);
}

fn refresh_repo(fx: &Fixture, vcx: &mut VisualTestContext) {
    let runtime = fx.state.read_with(vcx, |s, _| s.runtime.clone());
    let pid = fx.proj_a.id.clone();
    let reason = sage_repo_state::RefreshReason::UserRefresh;
    runtime
        .tokio_handle()
        .block_on(runtime.repo_state().refresh_and_wait(&pid, reason));
    fx.state.update(vcx, |s, cx| {
        let event = sage_gpui::runtime::BackendEvent::RepoStateChanged {
            project_id: Some(pid),
        };
        s.handle_backend_event(event, cx);
    });
    draw_settle(vcx);
}

fn mount<'a>(fx: &Fixture, cx: &'a mut TestAppContext) -> &'a mut VisualTestContext {
    mount_sized(fx, cx, (1280.0, 800.0))
}

fn mount_sized<'a>(
    fx: &Fixture,
    cx: &'a mut TestAppContext,
    size: (f32, f32),
) -> &'a mut VisualTestContext {
    let state = fx.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| {
        ShellHost(cx.new(|cx| WorkbenchView::new(state, w, cx)), size)
    });
    vcx.simulate_resize(gpui::size(px(size.0), px(size.1)));
    draw_settle(vcx);
    vcx
}

#[gpui::test]
fn agent_files_tree_and_editor_explorer_share_tree_lifecycle(cx: &mut TestAppContext) {
    for (mode, prefix) in [
        (WorkbenchWindowMode::Agent, "rp-tree-entry-"),
        (WorkbenchWindowMode::Editor, "explorer-entry-"),
    ] {
        let fx = fixture(cx, mode);
        let vcx = mount(&fx, cx);
        if mode == WorkbenchWindowMode::Agent {
            fx.state.update(vcx, |s, cx| {
                s.open_right_pane_lens(RightPaneLens::Files, cx)
            });
            draw_settle(vcx);
        }
        let sel = |rel: &str| -> &'static str { Box::leak(format!("{prefix}{rel}").into()) };
        click(vcx, sel("src"));
        click(vcx, sel("src/nested"));
        assert!(
            vcx.debug_bounds(sel("src/nested/deep.rs")).is_some(),
            "{mode:?}: expanding folders must list nested files"
        );
        assert!(vcx.debug_bounds(sel("node_modules")).is_none());

        fs::remove_dir_all(fx.repo_a.join("src/nested")).unwrap();
        click(vcx, sel("src"));
        click(vcx, sel("src"));
        assert!(
            vcx.debug_bounds(sel("src/lib.rs")).is_some()
                && vcx.debug_bounds(sel("src/nested")).is_none(),
            "{mode:?}: re-expanding must prune a folder deleted on disk"
        );

        let proj_b = fx.proj_b.clone();
        fx.state.update(vcx, |s, cx| {
            s.active_project = Some(proj_b);
            cx.notify();
        });
        draw_settle(vcx);
        assert!(
            vcx.debug_bounds(sel("b_only.txt")).is_some() && vcx.debug_bounds(sel("src")).is_none(),
            "{mode:?}: project switch must reset the tree to the new project"
        );
        let _ = fs::remove_dir_all(&fx.base);
    }
}

#[gpui::test]
fn artifact_comment_targets_and_unified_inline_comment_submission(cx: &mut TestAppContext) {
    // Removed lines anchor to the old side; context and added lines to the new side.
    let prepared = PreparedDiff::from_texts("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n", 600);
    let targets: Vec<_> = prepared
        .rows
        .iter()
        .filter_map(|r| r.comment_target())
        .collect();
    use DiffSide::{New, Old};
    assert_eq!(
        targets,
        [(New, 1), (Old, 2), (New, 2), (New, 3), (New, 4), (New, 5)]
    );
    assert_eq!((prepared.additions, prepared.deletions), (2, 1));
    let identical = PreparedDiff::from_texts("x\ny\n", "x\ny\n", 600);
    let code: Vec<_> = identical
        .rows
        .iter()
        .filter_map(|r| r.comment_target())
        .collect();
    assert_eq!(code, [(New, 1), (New, 2)]);
    let capped = PreparedDiff::from_texts("", &"l\n".repeat(5), 3);
    assert_eq!(
        capped
            .rows
            .iter()
            .filter_map(|r| r.comment_target())
            .count(),
        3
    );

    let fx = fixture(cx, WorkbenchWindowMode::Editor);
    let chat = fx
        .state
        .read_with(cx, |s, _| s.active_chat_id.clone().unwrap());
    let chips = |cx: &mut TestAppContext| -> Vec<(String, String)> {
        fx.state.read_with(cx, |s, _| {
            s.context_chips_for(&chat)
                .iter()
                .map(|c| (c.label.clone(), c.payload.clone()))
                .collect()
        })
    };

    // Shared submission path used by the Agent right pane (ActiveChat) and empty-body guard.
    let state = fx.state.clone();
    let attached = cx.update(|cx| {
        let empty = attach_line_comment(
            &state,
            "src/lib.rs",
            3,
            "  ",
            CommentDestination::ActiveChat,
            cx,
        );
        let ok = attach_line_comment(
            &state,
            "src/lib.rs",
            3,
            "tighten this",
            CommentDestination::ActiveChat,
            cx,
        );
        (empty, ok)
    });
    assert_eq!(attached, (false, true));
    assert_eq!(
        chips(cx),
        [(
            "Comment · lib.rs:3".to_owned(),
            "src/lib.rs:3\ntighten this".to_owned()
        )]
    );
    let sent = state.read_with(cx, |s, _| {
        sage_gpui::state::compose_prompt("", &[], s.context_chips_for(&chat))
    });
    assert_eq!(sent, "tighten this\n(Comment on `src/lib.rs:3`)");

    // Rendered Editor Diff tab: gutter `+` opens the shared box; Comment attaches the chip.
    fs::write(
        fx.repo_a.join("src/lib.rs"),
        "pub fn a() {}\npub fn b() {}\n",
    )
    .unwrap();
    let root = fx.proj_a.roots[0].id.clone();
    let vcx = mount(&fx, cx);
    fx.state.update(vcx, |s, cx| {
        s.open_diff_tab(
            ResourceRef {
                root_id: root,
                relative_path: "src/lib.rs".into(),
            },
            cx,
        );
    });
    draw_settle(vcx);
    click(vcx, "diff-cmt-1");
    vcx.simulate_keystrokes("n i c e");
    draw_settle(vcx);
    click(vcx, "diff-comment-submit");
    assert_eq!(
        chips(vcx).last(),
        Some(&(
            "Comment · lib.rs:2".to_owned(),
            "src/lib.rs:2\nnice".to_owned()
        )),
        "the shared inline comment box must attach the commented diff line"
    );
    assert!(vcx.debug_bounds("diff-comment-submit").is_none());

    let run = |vcx: &mut VisualTestContext, command| {
        fx.state
            .update(vcx, |state, cx| state.run_side_command(command, cx));
        draw_settle(vcx);
    };
    for (left, sent) in [("", "right"), ("left", "left Line 2: right")] {
        if !left.is_empty() {
            click(vcx, "diff-cmt-1");
            vcx.simulate_input(left);
        }
        run(vcx, SideCommand::SplitRight);
        click(vcx, "diff-cmt-1");
        vcx.simulate_input("right");
        run(vcx, SideCommand::Join);
        click(vcx, "diff-comment-submit");
        let kept = chips(vcx).last().map(|(_, text)| text.clone());
        assert_eq!(kept, Some(format!("src/lib.rs:2\n{sent}")));
    }
    let _ = fs::remove_dir_all(&fx.base);
}

#[gpui::test]
fn narrow_agent_right_pane_inline_comment_box_stays_inside_viewport(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    fx.state.update(cx, |s, _| s.sidebar_collapsed = false);
    let long_line = format!("pub fn b() {{ let s = \"{}\"; }}\n", "x".repeat(320));
    fs::write(
        fx.repo_a.join("src/lib.rs"),
        format!("pub fn a() {{}}\n{long_line}"),
    )
    .unwrap();
    let root = fx.proj_a.roots[0].id.clone();
    let vcx = mount_sized(&fx, cx, (946.0, 1040.0));
    fx.state.update(vcx, |s, cx| s.set_overview_open(false, cx));
    refresh_repo(&fx, vcx);
    fx.state.update(vcx, |s, cx| {
        s.open_diff_in_right_pane(
            ResourceRef {
                root_id: root,
                relative_path: "src/lib.rs".into(),
            },
            cx,
        );
    });
    draw_settle(vcx);
    click(vcx, "diff-cmt-1");
    vcx.simulate_keystrokes(&["w"; 120].join(" "));
    draw_settle(vcx);
    let submit = vcx
        .debug_bounds("diff-comment-submit")
        .expect("the inline comment box must render `Comment` at 946px");
    let gutter = vcx.debug_bounds("diff-cmt-1").unwrap();
    assert!(
        f32::from(submit.right()) < 946.0 && submit.left() > gutter.right(),
        "`Comment` must stay inside the right pane at 946px, got {submit:?} (gutter {gutter:?})"
    );
    let _ = fs::remove_dir_all(&fx.base);
}

#[gpui::test]
fn one_change_of_a_file_is_found_staged_and_undone_without_touching_the_others(
    cx: &mut TestAppContext,
) {
    let fx = fixture(cx, WorkbenchWindowMode::Editor);
    let file = fx.repo_a.join("src/lib.rs");
    let text = |changed: &[usize]| -> String {
        (1..=40)
            .map(|n| match changed.contains(&n) {
                true => format!("new {n}\r\n"),
                false => format!("line {n}\r\n"),
            })
            .collect()
    };
    fs::write(&file, text(&[])).unwrap();
    git(&fx.repo_a, &["commit", "-am", "forty lines"]);
    fs::write(&file, text(&[1, 20, 40])).unwrap();
    let staged = || {
        let show = Command::new("git")
            .current_dir(&fx.repo_a)
            .args(["show", ":src/lib.rs"])
            .output()
            .unwrap();
        String::from_utf8(show.stdout).unwrap()
    };
    let resource = ResourceRef {
        root_id: fx.proj_a.roots[0].id.clone(),
        relative_path: "src/lib.rs".into(),
    };
    let vcx = mount(&fx, cx);
    refresh_repo(&fx, vcx);
    fx.state
        .update(vcx, |s, cx| s.open_diff_tab(resource.clone(), cx));
    draw_settle(vcx);

    click(vcx, "diff-sc-uns");
    vcx.simulate_keystrokes("alt-f5 alt-f5");
    draw_settle(vcx);
    let stage = vcx.debug_bounds("Stage Block-1").unwrap().center();
    for click_count in [1, 2] {
        vcx.simulate_event(MouseDownEvent {
            position: stage,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        vcx.simulate_event(MouseUpEvent {
            position: stage,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        draw_settle(vcx);
        refresh_repo(&fx, vcx);
    }
    assert_eq!(staged(), text(&[20]));
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[1, 20, 40]));

    click(vcx, "diff-sc-all");
    assert!(vcx.debug_bounds("diff-fold-24").is_some());
    click(vcx, "diff-fold-5");
    assert!(vcx.debug_bounds("diff-fold-5").is_none());
    vcx.simulate_keystrokes("alt-f5");
    click(vcx, "Revert Block-0");
    fx.state.update(vcx, |s, cx| {
        s.open_file_tab(resource.clone(), cx);
        for tab in &mut s.editor_tabs {
            if let EditorTabKind::File { dirty, .. } = &mut tab.kind {
                *dirty = true;
            }
        }
        s.open_diff_tab(resource.clone(), cx);
    });
    draw_settle(vcx);
    click(vcx, "diff-undo-confirm");
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[1, 20, 40]));
    click(vcx, "Revert Block-0");
    assert!(vcx.debug_bounds("diff-undo-confirm").is_none());
    let told = |vcx: &mut VisualTestContext, words: &str| {
        fx.state.read_with(vcx, |s, _| {
            s.toasts.iter().any(|t| t.message.contains(words))
        })
    };
    assert!(told(vcx, "unsaved edits"));

    fx.state.update(vcx, |s, cx| {
        let file_tab = s.editor_tabs[1].id.clone();
        s.close_editor_tab(&file_tab, cx);
    });
    draw_settle(vcx);
    click(vcx, "Revert Block-0");
    vcx.simulate_keystrokes("escape");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("diff-undo-confirm").is_none());
    click(vcx, "Revert Block-0");
    fs::write(&file, text(&[1, 2, 20, 40])).unwrap();
    click(vcx, "diff-undo-confirm");
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[1, 2, 20, 40]));
    assert!(told(vcx, "moved or is partly staged"));

    fs::write(&file, text(&[1, 20, 40])).unwrap();
    refresh_repo(&fx, vcx);
    click(vcx, "Revert Block-0");
    click(vcx, "diff-undo-confirm");
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[20, 40]));
    assert_eq!(staged(), text(&[20]));

    refresh_repo(&fx, vcx);
    click(vcx, "diff-side-by-side");
    click(vcx, "diff-sc-uns");
    for (command, can_switch) in [(SideCommand::SplitRight, false), (SideCommand::Join, true)] {
        fx.state
            .update(vcx, |s, cx| s.run_side_command(command, cx));
        draw_settle(vcx);
        let button = vcx.debug_bounds("diff-side-by-side");
        assert_eq!(button.is_some(), can_switch);
        assert!(vcx.debug_bounds("diff-discard").is_some());
        assert!(
            vcx.debug_bounds("diff-unstage").is_none(),
            "the copy stays on Unstaged"
        );
    }
    fx.state.update(vcx, |s, cx| {
        s.open_on_other_side(cx, |s, cx| s.open_diff_tab(resource.clone(), cx));
    });
    draw_settle(vcx);
    assert!(vcx.debug_bounds("diff-unstage").is_some(), "opened on All");
    fx.state
        .update(vcx, |s, cx| s.run_side_command(SideCommand::Join, cx));
    draw_settle(vcx);
    click(vcx, "diff-next-change");
    click(vcx, "diff-discard");
    vcx.simulate_keystrokes("escape");
    draw_settle(vcx);
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[20, 40]));
    click(vcx, "diff-discard");
    fs::write(&file, text(&[2, 20, 40])).unwrap();
    refresh_repo(&fx, vcx);
    click(vcx, "diff-undo-confirm");
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[2, 20, 40]));
    assert!(told(vcx, "Look again first"));
    click(vcx, "diff-discard");
    click(vcx, "diff-undo-confirm");
    assert_eq!(fs::read_to_string(&file).unwrap(), text(&[20]));
    assert_eq!(staged(), text(&[20]));

    let long: String = (0..2_800).map(|n| format!("old {n}\n")).collect();
    fs::write(&file, &long).unwrap();
    git(&fx.repo_a, &["commit", "-am", "long file"]);
    fs::write(&file, long.replace("old", "new")).unwrap();
    refresh_repo(&fx, vcx);
    assert!(vcx.debug_bounds("diff-cmt-1").is_some());
    assert!(vcx.debug_bounds("Revert Block-0").is_none());
    let _ = fs::remove_dir_all(&fx.base);
}

#[gpui::test]
fn a_line_comment_follows_its_code_when_the_file_changes(cx: &mut TestAppContext) {
    for mode in [WorkbenchWindowMode::Editor, WorkbenchWindowMode::Agent] {
        let fx = fixture(cx, mode);
        let path = fx.repo_a.join("src/lib.rs");
        let saved = fs::read_to_string(&path).unwrap();
        let chat = fx
            .state
            .read_with(cx, |s, _| s.active_chat_id.clone().unwrap());
        fs::write(&path, format!("{saved}one\ntwo\nthree\n")).unwrap();
        let resource = ResourceRef {
            root_id: fx.proj_a.roots[0].id.clone(),
            relative_path: "src/lib.rs".into(),
        };
        let first = saved.lines().count();
        let vcx = mount_sized(&fx, cx, (1400.0, 1000.0));
        refresh_repo(&fx, vcx);
        fx.state.update(vcx, |s, cx| match mode {
            WorkbenchWindowMode::Editor => s.open_diff_tab(resource, cx),
            _ => {
                s.set_overview_open(false, cx);
                s.open_diff_in_right_pane(resource, cx);
            }
        });
        draw_settle(vcx);
        let comment_on_two = |vcx: &mut VisualTestContext| {
            click(vcx, format!("diff-cmt-{}", first + 1).leak());
            vcx.simulate_keystrokes("n o");
        };
        let change = |text: String, vcx: &mut VisualTestContext| {
            fs::write(&path, text).unwrap();
            refresh_repo(&fx, vcx);
            draw_settle(vcx);
        };
        let send = |vcx: &mut VisualTestContext| {
            click(vcx, "diff-comment-submit");
            fx.state.read_with(vcx, |s, _| {
                s.context_chips_for(&chat).last().unwrap().payload.clone()
            })
        };

        comment_on_two(vcx);
        fs::write(fx.repo_a.join("a_new_file.rs"), "new\n").unwrap();
        change(format!("top\n{saved}zero\none\ntwo\nthree\n"), vcx);
        assert!(vcx.debug_bounds("diff-comment-lines-changed").is_none());
        vcx.simulate_keystrokes("t e");
        assert_eq!(send(vcx), format!("src/lib.rs:{}\nnote", first + 4));

        change(format!("{saved}one\ntwo\nthree\n"), vcx);
        comment_on_two(vcx);
        change(format!("{saved}one\nother\nthree\n"), vcx);
        assert!(vcx.debug_bounds("diff-comment-lines-changed").is_some());
        change(format!("{saved}one\ntwo\nthree\n"), vcx);
        assert!(vcx.debug_bounds("diff-comment-lines-changed").is_none());
        change(saved.clone(), vcx);
        if mode == WorkbenchWindowMode::Editor {
            let sent = send(vcx);
            assert!(sent.contains("  +one\n> +two\n  +three\n"), "{sent}");
            assert!(sent.ends_with("\nno"), "{sent}");
        } else {
            assert!(vcx.debug_bounds("rp-unsent-comment-1").is_some());
            click(vcx, "diff-cmt-0");
            vcx.simulate_keystrokes("x");
            assert_eq!(send(vcx), "a_new_file.rs:1\nx", "a new box starts empty");
            change(format!("{saved}zero\none\ntwo\nthree\n"), vcx);
            assert!(vcx.debug_bounds("rp-unsent-comment-1").is_none());
            click(vcx, "rp-next-file");
            assert_eq!(send(vcx), format!("src/lib.rs:{}\nno", first + 3));
        }
        let _ = fs::remove_dir_all(&fx.base);
    }
}

#[gpui::test]
fn a_changed_file_opens_in_place_between_the_other_files(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    let long: String = (0..200).map(|n| format!("line {n}\n")).collect();
    fs::write(fx.repo_a.join("README.md"), "# b\n").unwrap();
    fs::write(fx.repo_a.join("src/lib.rs"), &long).unwrap();
    for n in 10..70 {
        fs::write(fx.repo_a.join(format!("z{n}.rs")), "z\n").unwrap();
    }
    fs::write(fx.repo_a.join("z69.rs"), &long).unwrap();
    let resource = ResourceRef {
        root_id: fx.proj_a.roots[0].id.clone(),
        relative_path: "README.md".into(),
    };
    let vcx = mount_sized(&fx, cx, (1400.0, 1000.0));
    refresh_repo(&fx, vcx);
    fx.state.update(vcx, |s, cx| {
        s.set_overview_open(false, cx);
        s.open_diff_in_right_pane(resource, cx);
    });
    draw_settle(vcx);
    let top = |vcx: &mut VisualTestContext, part| vcx.debug_bounds(part).map(|b| b.top());
    let (first, line, second) = ("rp-chg-0", "diff-cmt-0", "rp-chg-1");
    assert!(top(vcx, first) < top(vcx, line) && top(vcx, line) < top(vcx, second));

    let place = top(vcx, second);
    click(vcx, second);
    assert!(top(vcx, second) <= place && top(vcx, second) < top(vcx, line));
    assert!(
        top(vcx, first).is_some(),
        "the other files stay in the list"
    );
    let below = vcx.debug_bounds(second).unwrap().center() + point(px(0.0), px(300.0));
    let scroll = |vcx: &mut VisualTestContext| {
        vcx.simulate_event(ScrollEvent {
            position: below,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-500.0))),
            ..Default::default()
        });
        draw_settle(vcx);
    };
    scroll(vcx);
    assert!(top(vcx, line).is_none() && top(vcx, first).is_none());
    let name = vcx.debug_bounds(second).unwrap();
    let arrow = point(name.left() + px(6.0), name.center().y);
    vcx.simulate_click(arrow, Modifiers::default());
    draw_settle(vcx);
    assert!(
        top(vcx, "rp-chg-2").is_some(),
        "the name stays on top and folds the file"
    );
    assert!(top(vcx, "diff-cmt-150").is_none());
    click(vcx, second);
    assert!(top(vcx, "diff-comment-submit").is_none());
    click(vcx, "rp-next-file");
    assert!(top(vcx, "rp-chg-2") < top(vcx, line));

    click(vcx, "rp-prev-file");
    let place = (0..40).find_map(|_| {
        scroll(vcx);
        top(vcx, "rp-chg-50")
    });
    let longer = long + &"more\n".repeat(8);
    fs::write(fx.repo_a.join("src/lib.rs"), longer).unwrap();
    refresh_repo(&fx, vcx);
    draw_settle(vcx);
    assert!(place.is_some() && top(vcx, "rp-chg-50") == place);

    let last = ResourceRef {
        root_id: fx.proj_a.roots[0].id.clone(),
        relative_path: "z69.rs".into(),
    };
    fx.state
        .update(vcx, |s, cx| s.open_diff_in_right_pane(last, cx));
    draw_settle(vcx);
    for expanded in [true, false] {
        fx.state.update(vcx, |s, cx| {
            s.right_pane_expanded = expanded;
            cx.notify();
        });
    }
    let above = top(vcx, "rp-chg-60");
    assert!(above.is_some() && above < top(vcx, "rp-chg-61"));
    assert!(top(vcx, "rp-chg-61") < top(vcx, line));
    let _ = fs::remove_dir_all(&fx.base);
}

#[gpui::test]
fn an_unsent_comment_goes_with_a_new_chat_when_its_first_message_is_sent(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    fs::write(fx.repo_a.join("src/lib.rs"), "pub fn b() {}\n").unwrap();
    let vcx = mount_sized(&fx, cx, (1400.0, 1000.0));
    refresh_repo(&fx, vcx);
    fx.state.update(vcx, |s, cx| {
        s.active_chat_id = None;
        s.sync_right_pane_tabs();
        let harness = s.harnesses.first_mut().unwrap();
        harness.install_state = "available".into();
        harness.binding_id = Some("test-binding".into());
        s.selected_harness_id = Some(harness.id.clone());
        s.set_overview_open(false, cx);
        let resource = ResourceRef {
            root_id: fx.proj_a.roots[0].id.clone(),
            relative_path: "src/lib.rs".into(),
        };
        s.open_diff_in_right_pane(resource, cx);
    });
    draw_settle(vcx);
    click(vcx, "diff-cmt-1");
    vcx.simulate_keystrokes("n o");
    draw_settle(vcx);
    fx.state.update(vcx, |s, cx| {
        s.dispatch_prompt_to_chat(None, "hello".into(), false, cx)
            .unwrap();
    });
    draw_settle(vcx);
    let chat = fx.state.read_with(vcx, |s, _| s.active_chat_id.clone());
    let chat = chat.expect("the first message creates the chat");
    click(vcx, "diff-comment-submit");
    let sent = fx.state.read_with(vcx, |s, _| {
        s.context_chips_for(&chat).last().unwrap().payload.clone()
    });
    assert_eq!(sent, "src/lib.rs:1\nno");
    let _ = fs::remove_dir_all(&fx.base);
}
