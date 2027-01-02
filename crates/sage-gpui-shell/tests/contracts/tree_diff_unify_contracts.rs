use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{
    AppContext as _, Entity, IntoElement, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement as _, Styled as _, TestAppContext,
    VisualTestContext, div, point, px,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{
    Comparison, EditorTabKind, RightPaneLens, SideCommand, WorkbenchState,
};
use sage_gpui_shell::shell::WorkbenchView;
use sage_test_support::TestTempDir;
use sage_workbench_store::{CommittedChange, PullRequestRecord};

struct Fixture {
    _base: TestTempDir,
    repo_a: PathBuf,
    proj_a: ProjectSummary,
    proj_b: ProjectSummary,
    state: Entity<WorkbenchState>,
}

impl Fixture {
    fn file(&self, path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.proj_a.roots[0].id.clone(),
            relative_path: path.into(),
        }
    }
}

fn fixture(cx: &mut TestAppContext, mode: WorkbenchWindowMode) -> Fixture {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-tree-diff");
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
    git(&repo_a, &["config", "user.name", "Sage"]);
    git(&repo_a, &["config", "user.email", "test@sage.local"]);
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
        _base: base,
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
        .block_on(runtime.engine().repo_state().refresh_and_wait(&pid, reason));
    fx.state.update(vcx, |s, cx| {
        let event = sage_gpui_core::runtime::BackendEvent::RepoStateChanged {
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
fn both_file_trees_forget_deleted_folders_and_the_project_before(cx: &mut TestAppContext) {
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
        fs::write(fx.repo_a.join("src/plan.md"), "Plan").unwrap();
        refresh_repo(&fx, vcx);
        assert!(
            vcx.debug_bounds(sel("src/plan.md")).is_some(),
            "{mode:?}: a new file must show without a press on Refresh"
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
    }
}

#[gpui::test]
fn a_line_comment_names_its_line_and_survives_joining_both_sides(cx: &mut TestAppContext) {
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

    fs::write(
        fx.repo_a.join("src/lib.rs"),
        "pub fn a() {}\npub fn b() {}\n",
    )
    .unwrap();
    let vcx = mount(&fx, cx);
    fx.state.update(vcx, |s, cx| {
        s.open_diff_tab(fx.file("src/lib.rs"), cx);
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
}

#[gpui::test]
fn a_note_on_lines_of_a_pull_request_goes_to_the_thread_that_wrote_it(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Editor);
    let (runtime, project_id) = fx
        .state
        .read_with(cx, |s, _| (s.runtime.clone(), fx.proj_a.id.clone()));
    let other_project = fx.proj_b.id.clone();
    let writer = runtime.create_chat(&project_id).unwrap();
    let title = "Rank threads by the last time somebody answered in them";
    runtime.rename_chat(&project_id, &writer, title).unwrap();
    let newer_elsewhere = runtime.create_chat(&other_project).unwrap();
    let session = "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,
        binding_digest,capabilities_json,state,residency,legacy,revision,projection_revision,
        created_at,updated_at,terminal_at)
        VALUES(?2,?1,?2,1,'claude-acp',?3,'{}','failed','cold',0,1,1,1000,?4,?4)";
    let connection = runtime.engine().database().write_connection().unwrap();
    for (project, chat, updated) in [
        (&project_id, &writer, 2000),
        (&other_project, &newer_elsewhere, 3000),
    ] {
        connection
            .execute(session, (project, chat, "0".repeat(64), updated))
            .unwrap();
    }
    drop(connection);
    git(&fx.repo_a, &["checkout", "-q", "-b", "ranking"]);
    let text = "pub fn a() {}\npub fn b() {}\npub fn c() {}\npub fn d() {}\n";
    fs::write(fx.repo_a.join("src/lib.rs"), text).unwrap();
    git(&fx.repo_a, &["commit", "-qam", "Rank"]);
    let vcx = mount_sized(&fx, cx, (720.0, 800.0));
    fx.state.update(vcx, |s, cx| {
        let record = PullRequestRecord {
            number: 348,
            url: "https://github.com/octo/studio/pull/348".into(),
            head_ref: Some("ranking".into()),
            ..PullRequestRecord::default()
        };
        for chat in [&writer, &newer_elsewhere] {
            s.chat_pull_requests
                .insert(chat.clone(), vec![record.clone()]);
        }
        let change = CommittedChange::PullRequest {
            number: 348,
            base: "refs/heads/main".into(),
            head: "refs/heads/ranking".into(),
        };
        s.open_diff_tab(fx.file("src/lib.rs"), cx);
        let tab = s.editor_tabs.last_mut().unwrap();
        if let EditorTabKind::Diff { compared, .. } = &mut tab.kind {
            *compared = Some(Comparison::Committed(change));
        }
    });
    draw_settle(vcx);

    click(vcx, "diff-cmt-1");
    vcx.simulate_input("Add a test");
    let last = vcx.debug_bounds("diff-cmt-3").unwrap().center();
    vcx.simulate_click(last, Modifiers::shift());
    draw_settle(vcx);
    let [note, heading, send] = ["box", "heading", "submit"]
        .map(|part| vcx.debug_bounds(format!("diff-comment-{part}").leak()))
        .map(Option::unwrap);
    assert!(heading.bottom() < send.top(), "the heading has its own row");
    assert!(heading.size.height > px(18.0), "a long heading wraps");
    assert!(heading.right() < note.right());
    click(vcx, "diff-comment-submit");
    let sent = "Add a test\n(Comment on `src/lib.rs (pull request #348, compared with main):2-4`)";
    fx.state.read_with(vcx, |s, _| {
        assert_eq!(
            s.restored_drafts.get(&writer).map(String::as_str),
            Some(sent)
        );
        let open = s.active_chat_id.as_ref().unwrap();
        assert!(s.context_chips_for(open).is_empty());
    });
    assert!(vcx.debug_bounds("diff-comment-submit").is_none());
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
    let resource = fx.file("src/lib.rs");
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
    click(vcx, "diff-fold-5");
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
    click(vcx, "diff-sc-uns");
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
        let resource = fx.file("src/lib.rs");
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
    }
}

#[gpui::test]
fn a_comment_over_folded_lines_changes_only_with_them(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Editor);
    let path = fx.repo_a.join("src/lib.rs");
    let write = |changed: &[usize]| {
        let line = |n| match changed.contains(&n) {
            true => format!("new {n}\n"),
            false => format!("line {n}\n"),
        };
        fs::write(&path, (1..=40).map(line).collect::<String>()).unwrap();
    };
    write(&[]);
    git(&fx.repo_a, &["commit", "-qam", "Forty lines"]);
    write(&[2, 39]);
    let vcx = mount_sized(&fx, cx, (1400.0, 1000.0));
    refresh_repo(&fx, vcx);
    let resource = fx.file("src/lib.rs");
    fx.state.update(vcx, |s, cx| s.open_diff_tab(resource, cx));
    draw_settle(vcx);
    click(vcx, "diff-cmt-2");
    let last = vcx.debug_bounds("diff-cmt-40").unwrap().center();
    vcx.simulate_click(last, Modifiers::shift());
    for (changed, is_marked) in [
        (&[2, 39][..], false),
        (&[2, 20, 39], true),
        (&[2, 39], false),
    ] {
        write(changed);
        fs::write(fx.repo_a.join("other.rs"), format!("{is_marked}")).unwrap();
        refresh_repo(&fx, vcx);
        draw_settle(vcx);
        let mark = vcx.debug_bounds("diff-comment-lines-changed");
        assert_eq!(mark.is_some(), is_marked, "{changed:?}");
    }
}

#[gpui::test]
fn an_unsent_comment_goes_with_a_new_chat_when_its_first_message_is_sent(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    fs::write(fx.repo_a.join("src/lib.rs"), "pub fn b() {}\n").unwrap();
    let vcx = mount_sized(&fx, cx, (1400.0, 1000.0));
    refresh_repo(&fx, vcx);
    fx.state.update(vcx, |s, cx| {
        s.open_surface_page(sage_gpui_core::state::SurfacePage::Now, cx);
        s.active_chat_id = None;
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.sync_right_pane_tabs();
        let harness = s.harnesses.first_mut().unwrap();
        harness.install_state = "available".into();
        harness.binding_id = Some("test-binding".into());
        s.selected_harness_id = Some(harness.id.clone());
        s.set_overview_open(false, cx);
        let resource = fx.file("src/lib.rs");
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
    fx.state.update(vcx, |s, cx| {
        s.create_projectless_new_chat(cx);
        s.navigate_back(cx);
        assert_eq!(s.active_chat_id.as_ref(), Some(&chat));
        s.navigate_back(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Surface);
    });
}

#[gpui::test]
fn the_keyboard_opens_folders_and_files_in_the_right_pane(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    let vcx = mount(&fx, cx);
    fx.state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Files, cx)
    });
    draw_settle(vcx);
    let press = |vcx: &mut VisualTestContext, keys: &'static str| {
        for key in keys.split(' ') {
            vcx.simulate_keystrokes(key);
            draw_settle(vcx);
            let keystroke = Keystroke::parse(key).unwrap();
            vcx.simulate_event(KeyUpEvent { keystroke });
            draw_settle(vcx);
        }
    };
    click(vcx, "rp-tree-refresh");
    vcx.update(|window, cx| window.focus_next(cx));
    press(vcx, "down shift-f10");
    assert!(vcx.debug_bounds("rp-files-tree-ctx").is_some());
    press(vcx, "escape home");
    let refresh = vcx.debug_bounds("rp-tree-refresh").unwrap();
    let filter = refresh.center() - point(px(60.0), px(0.0));
    vcx.simulate_click(filter, Modifiers::default());
    for _ in 0..2 {
        vcx.update(|window, cx| window.focus_next(cx));
    }
    press(vcx, "enter down right");
    assert!(
        vcx.debug_bounds("rp-tree-entry-src/nested/deep.rs")
            .is_some()
    );
    press(vcx, "down left left");
    assert!(
        vcx.debug_bounds("rp-tree-entry-src/nested/deep.rs")
            .is_none()
    );
    press(vcx, "end home down down shift-f10");
    assert!(vcx.debug_bounds("rp-files-tree-ctx").is_some());
    press(vcx, "escape end");
    fs::remove_file(fx.repo_a.join("README.md")).unwrap();
    click(vcx, "rp-tree-refresh");
    press(vcx, "enter");
    fx.state.read_with(vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        let titles: Vec<_> = s.editor_tabs.iter().map(|tab| &tab.title).collect();
        assert_eq!(titles, ["lib.rs"]);
    });
}

#[gpui::test]
fn a_filtered_file_list_shows_a_new_file_without_a_press_on_refresh(cx: &mut TestAppContext) {
    let fx = fixture(cx, WorkbenchWindowMode::Agent);
    let vcx = mount(&fx, cx);
    fx.state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Files, cx)
    });
    draw_settle(vcx);
    let refresh = vcx.debug_bounds("rp-tree-refresh").unwrap();
    let filter = refresh.center() - point(px(60.0), px(0.0));
    vcx.simulate_click(filter, Modifiers::default());
    vcx.simulate_input("fresh");
    draw_settle(vcx);
    let fresh = "rp-tree-entry-src/fresh.rs";
    assert!(vcx.debug_bounds(fresh).is_none());
    fs::write(fx.repo_a.join("src/fresh.rs"), "").unwrap();
    sage_workspace::path_index::invalidate_project(&fx.proj_a.id);
    refresh_repo(&fx, vcx);
    assert!(vcx.debug_bounds(fresh).is_some());
}
