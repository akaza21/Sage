use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gpui::{
    AppContext as _, ClipboardItem, KeyUpEvent, Keystroke, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px,
};
use lsp_types::Position;
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, RuntimeEvent};
use sage_gpui_core::state::{
    ActiveOverlay, EditorRailTab, EditorTab, EditorTabKind, MessageAction, SideCommand,
    SurfacePage, WorkbenchState,
};
use sage_gpui_editor::editor::EditorCommand;
use sage_gpui_shell::shell::WorkbenchView;
use sage_gpui_shell::shell::close_guard::{confirm_quit_text_with_terminals, handle_explicit_quit};
use sage_repo_state::RefreshReason;
use sage_test_support::TestTempDir;
use tokio::sync::broadcast::error::RecvError;

use crate::editor_steps::{click, settle, wait_until};

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn setup_repo_workbench(
    cx: &mut TestAppContext,
    tag: &str,
    files: &[(&str, &str)],
) -> (
    TestTempDir,
    PathBuf,
    BackendRuntime,
    String,
    String,
    gpui::Entity<WorkbenchState>,
    VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(sage_gpui_shell::shell::register_keybindings);
    let base = TestTempDir::new(&format!("sage-discard-{tag}"));
    let repo = base.join("repo");
    fs::create_dir_all(&repo).expect("create repo dir");
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    for (rel, body) in files {
        let p = repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, body).expect("write seed");
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial commit"]);

    let rt = BackendRuntime::open_in(base.join("profile")).expect("open runtime");
    let proj = rt
        .create_project(&repo)
        .expect("create project")
        .project
        .expect("project record");
    let (pid, root_id) = (proj.id.clone(), proj.roots[0].id.clone());
    let mut rx = rt.subscribe_runtime_events();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.sidebar_collapsed = false;
        s.editor_rail_tab = EditorRailTab::Git;
        s
    });
    let weak_state = state.downgrade();
    cx.update(|app| {
        app.spawn(async move |cx| {
            loop {
                let ev = match rx.recv().await {
                    Ok(ev) => ev,
                    Err(RecvError::Lagged(_)) => RuntimeEvent::Local(BackendEvent::Resync),
                    Err(RecvError::Closed) => break,
                };
                let keep_going = cx.update(|cx| {
                    if let Some(entity) = weak_state.upgrade() {
                        entity.update(cx, |state, cx| state.handle_runtime_events(vec![ev], cx));
                        true
                    } else {
                        false
                    }
                });
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    });
    let st = state.clone();
    let window = cx.add_window(move |w, cx| WorkbenchView::new(st, w, cx));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    settle(&mut vcx);
    (base, repo, rt, pid, root_id, state, vcx)
}

fn refresh_git_state(
    rt: &BackendRuntime,
    pid: &str,
    state: &gpui::Entity<WorkbenchState>,
    vcx: &mut VisualTestContext,
) {
    let _ = rt.tokio_handle().block_on(
        rt.engine()
            .repo_state()
            .refresh_and_wait(pid, RefreshReason::UserRefresh),
    );
    state.update(vcx, |s, cx| {
        s.handle_backend_event(
            BackendEvent::RepoStateChanged {
                project_id: Some(pid.to_owned()),
            },
            cx,
        );
    });
    settle(vcx);
}

fn focus_code_editor(vcx: &mut VisualTestContext) {
    wait_until(vcx, "code editor body visible", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    let body = vcx
        .debug_bounds("code-tab-editor-body")
        .expect("code editor body bounds");
    vcx.simulate_click(body.center(), Modifiers::default());
    settle(vcx);
}

const REPLACE: &str = if cfg!(target_os = "macos") {
    "cmd-alt-f"
} else {
    "ctrl-h"
};
const REPLACE_ALL: &str = "secondary-alt-enter";
const SEARCH: &str = "secondary-shift-f";

fn resource(root_id: &str, path: &str) -> ResourceRef {
    ResourceRef {
        root_id: root_id.into(),
        relative_path: path.into(),
    }
}

fn read_active_editor_text(vcx: &mut VisualTestContext) -> String {
    focus_code_editor(vcx);
    vcx.simulate_keystrokes("secondary-a");
    vcx.simulate_keystrokes("secondary-c");
    settle(vcx);
    vcx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

fn second_click(vcx: &mut VisualTestContext, selector: &'static str) {
    let position = vcx.debug_bounds(selector).expect(selector).center();
    let (modifiers, button) = (Modifiers::default(), gpui::MouseButton::Left);
    vcx.simulate_event(gpui::MouseDownEvent {
        position,
        modifiers,
        button,
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        position,
        modifiers,
        button,
        click_count: 2,
    });
    settle(vcx);
}

fn click_discard_row(vcx: &mut VisualTestContext, root_id: &str, path: &str) {
    let [row, disc, ok] = ["", "-disc", "-question-ok"]
        .map(|part| &*format!("scm-changes-{root_id}:{path}{part}").leak());
    wait_until(vcx, "the changed row", |vcx| {
        vcx.debug_bounds(row).is_some()
    });
    let over = vcx.debug_bounds(row).unwrap().center();
    vcx.simulate_mouse_move(over, None, Modifiers::default());
    settle(vcx);
    click(vcx, disc);
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.debug_bounds(ok).is_none());
    click(vcx, disc);
    click(vcx, ok);
}

fn let_disk_work_end(vcx: &mut VisualTestContext) {
    for _ in 0..8 {
        settle(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn tab_is_dirty(
    state: &gpui::Entity<WorkbenchState>,
    vcx: &mut VisualTestContext,
    rel_path: &str,
) -> bool {
    state.read_with(vcx, |s, _| {
        s.editor_tabs
            .iter()
            .find_map(|t| match &t.kind {
                EditorTabKind::File {
                    resource, dirty, ..
                } if resource.relative_path == rel_path => Some(*dirty),
                _ => None,
            })
            .expect("file tab present")
    })
}

#[gpui::test]
fn git_discard_reloads_active_clean_tab_and_clears_gutter(cx: &mut TestAppContext) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "active-clean", &[("alpha.txt", "alpha committed\n")]);
    fs::write(repo.join("alpha.txt"), "alpha modified on disk\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    let alpha = resource(&root_id, "alpha.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(alpha, cx));
    wait_until(&mut vcx, "alpha mounted with pre-discard text", |vcx| {
        read_active_editor_text(vcx) == "alpha modified on disk\n"
    });
    wait_until(&mut vcx, "alpha gutter shows diff before discard", |vcx| {
        vcx.debug_bounds("code-tab-gutter-dirty").is_some()
    });
    click_discard_row(&mut vcx, &root_id, "alpha.txt");
    wait_until(&mut vcx, "active clean tab reloads reverted text", |vcx| {
        read_active_editor_text(vcx) == "alpha committed\n"
    });
    wait_until(&mut vcx, "alpha gutter cleared after discard", |vcx| {
        vcx.debug_bounds("code-tab-gutter-clean").is_some()
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "alpha.txt"));

    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("end ! ");
    settle(&mut vcx);
    assert!(tab_is_dirty(&state, &mut vcx, "alpha.txt"));
    let prev_save_rev = state.read_with(&vcx, |s, _| s.editor_save_revision);
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "save succeeds after discard reload", |vcx| {
        state.read_with(vcx, |s, _| s.editor_save_revision != prev_save_rev)
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "alpha.txt"));
    assert!(
        !state.read_with(&vcx, |s, _| s.toasts.iter().any(|t| t.is_error)),
        "reloaded clean tab must save without conflict error"
    );

    let file = repo.join("alpha.txt");
    for text_of_others in [None, Some("from another program\n")] {
        fs::remove_file(&file).unwrap();
        refresh_git_state(&rt, &pid, &state, &mut vcx);
        wait_until(&mut vcx, "the tab says that its file is gone", |vcx| {
            vcx.debug_bounds("code-write-again").is_some()
        });
        if let Some(text) = text_of_others {
            fs::write(&file, text).unwrap();
        }
        click(&mut vcx, "code-write-again");
        wait_until(&mut vcx, "the save is done", |vcx| {
            file.exists() && vcx.debug_bounds("code-write-again").is_none()
        });
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "from another program\n");
}

#[gpui::test]
fn git_discard_reloads_mounted_inactive_clean_tab_and_preserves_unrelated_cursor(
    cx: &mut TestAppContext,
) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(
        cx,
        "inactive-clean",
        &[
            ("alpha.txt", "alpha committed\n"),
            ("beta.txt", "beta committed\n"),
            ("keep.txt", "keep line 1\nkeep line 2\n"),
        ],
    );
    fs::write(repo.join("beta.txt"), "beta modified on disk\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    let alpha = resource(&root_id, "alpha.txt");
    let beta = resource(&root_id, "beta.txt");
    let keep = resource(&root_id, "keep.txt");

    state.update(&mut vcx, |s, cx| s.open_file_tab(keep.clone(), cx));
    wait_until(&mut vcx, "keep mounted and loaded", |vcx| {
        read_active_editor_text(vcx) == "keep line 1\nkeep line 2\n"
    });
    state.update(&mut vcx, |s, cx| {
        s.editor_pending_line = Some((keep.clone(), Some(Position::new(1, 0))));
        cx.notify();
    });
    wait_until(&mut vcx, "keep cursor at Ln 2, Col 1", |vcx| {
        vcx.debug_bounds("code-tab-cursor-2-1").is_some()
    });

    state.update(&mut vcx, |s, cx| s.open_file_tab(beta.clone(), cx));
    wait_until(&mut vcx, "beta mounted with pre-discard text", |vcx| {
        read_active_editor_text(vcx) == "beta modified on disk\n"
    });
    state.update(&mut vcx, |s, cx| s.open_file_tab(alpha, cx));
    wait_until(&mut vcx, "alpha active while beta hidden", |vcx| {
        read_active_editor_text(vcx) == "alpha committed\n"
    });

    click_discard_row(&mut vcx, &root_id, "beta.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(beta.clone(), cx));
    wait_until(
        &mut vcx,
        "mounted inactive clean tab reloads on activation",
        |vcx| read_active_editor_text(vcx) == "beta committed\n",
    );
    fs::write(repo.join("beta.txt"), "beta agent edit\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    wait_until(&mut vcx, "beta shows agent edit", |vcx| {
        read_active_editor_text(vcx) == "beta agent edit\n"
    });
    state.update(&mut vcx, |s, cx| s.set_window_mode(Agent, cx));
    settle(&mut vcx);
    rt.git_mutate_file(&pid, &beta, GitFileMutationAction::Discard)
        .expect("discard beta while in Agent mode");
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    state.update(&mut vcx, |s, cx| s.set_window_mode(Editor, cx));
    wait_until(&mut vcx, "beta reloads on return from Agent mode", |vcx| {
        read_active_editor_text(vcx) == "beta committed\n"
    });

    state.update(&mut vcx, |s, cx| s.open_file_tab(keep, cx));
    settle(&mut vcx);
    assert!(
        vcx.debug_bounds("code-tab-cursor-2-1").is_some(),
        "unrelated clean tab must not be reloaded or have its cursor reset"
    );
}

#[gpui::test]
fn a_click_beside_the_files_of_source_control_never_types_in_the_open_file(
    cx: &mut TestAppContext,
) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "beside", &[("a.txt", "one\n")]);
    fs::write(repo.join("a.txt"), "two\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let file = resource(&root_id, "a.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    focus_code_editor(&mut vcx);
    vcx.update(|window, _| window.activate_window());
    let [row, discard, ok] = ["", "-disc", "-question-ok"]
        .map(|part| &*format!("scm-changes-{root_id}:a.txt{part}").leak());
    let type_after_click = |vcx: &mut VisualTestContext, spot| {
        vcx.simulate_click(spot, Modifiers::default());
        settle(vcx);
        vcx.simulate_input("typed");
        settle(vcx);
    };

    let shown = vcx.debug_bounds(row).unwrap();
    let below = gpui::point(shown.center().x, shown.bottom() + shown.size.height);
    type_after_click(&mut vcx, below);
    assert_eq!(read_active_editor_text(&mut vcx), "two\n");

    vcx.simulate_mouse_move(shown.center(), None, Modifiers::default());
    settle(&mut vcx);
    click(&mut vcx, discard);
    let button = vcx.debug_bounds(ok).unwrap();
    let words = gpui::point(button.center().x, button.top() - gpui::px(10.0));
    type_after_click(&mut vcx, words);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds(ok).is_none());
    assert_eq!(read_active_editor_text(&mut vcx), "two\n");
}

#[gpui::test]
fn the_discard_question_of_the_last_row_can_be_clicked(cx: &mut TestAppContext) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "last-row", &[("a.txt", "one\n")]);
    for index in 100..160 {
        fs::write(repo.join(format!("{index}.txt")), "new\n").unwrap();
    }
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    vcx.dispatch_action(EditorCommand::ShowSourceControl);
    settle(&mut vcx);
    vcx.simulate_keystrokes("end");
    settle(&mut vcx);
    click_discard_row(&mut vcx, &root_id, "159.txt");
    wait_until(&mut vcx, "the file is gone", |_| {
        !repo.join("159.txt").exists()
    });
}

#[gpui::test]
fn a_conflict_is_marked_as_resolved_after_a_question(cx: &mut TestAppContext) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "conflict", &[("a.txt", "one\n")]);
    git(&repo, &["checkout", "-qb", "other"]);
    fs::write(repo.join("a.txt"), "theirs\n").unwrap();
    git(&repo, &["commit", "-qam", "theirs"]);
    git(&repo, &["checkout", "-q", "-"]);
    fs::write(repo.join("a.txt"), "ours\n").unwrap();
    git(&repo, &["stash", "-q"]);
    git(&repo, &["merge", "-q", "--ff-only", "other"]);
    let popped = std::process::Command::new("git")
        .args(["stash", "pop"])
        .current_dir(&repo)
        .output();
    assert!(!popped.unwrap().status.success());
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let is_conflicted = |vcx: &mut VisualTestContext| {
        state.read_with(vcx, |s, _| {
            let mut changes = s.repositories.roots.iter().flat_map(|root| &root.changes);
            changes.any(|change| change.index_status == "conflicted")
        })
    };

    let row = &*format!("scm-conflicts-{root_id}:a.txt").leak();
    wait_until(&mut vcx, "the conflict", |vcx| {
        vcx.debug_bounds(row).is_some()
    });
    click(&mut vcx, "scm-message");
    vcx.simulate_input("x");
    vcx.simulate_keystrokes("secondary-enter");
    settle(&mut vcx);
    state.read_with(&vcx, |s, _| {
        let said = &s.toasts.last().unwrap().message;
        assert!(said.contains("still have conflicts"), "{said}");
    });
    vcx.simulate_keystrokes("backspace");
    let over = vcx.debug_bounds(row).unwrap().center();
    vcx.simulate_mouse_move(over, None, Modifiers::default());
    settle(&mut vcx);
    click(&mut vcx, format!("{row}-resolved").leak());
    wait_until(&mut vcx, "the question about the marks", |vcx| {
        vcx.debug_bounds("scm-question-ok").is_some()
    });
    assert!(is_conflicted(&mut vcx));
    click(&mut vcx, "scm-question-ok");
    wait_until(&mut vcx, "the file is resolved", |vcx| !is_conflicted(vcx));
    assert!(
        fs::read_to_string(repo.join("a.txt"))
            .unwrap()
            .contains("<<<")
    );

    git(&repo, &["commit", "-qam", "resolved"]);
    git(&repo, &["checkout", "-qb", "later", "HEAD~1"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "later"]);
    git(&repo, &["checkout", "-q", "-"]);
    git(&repo, &["merge", "-q", "--no-ff", "--no-commit", "later"]);
    let message = repo.join(".git/MERGE_MSG");
    let late = message.with_extension("late");
    fs::rename(&message, &late).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    wait_until(&mut vcx, "the merge", |vcx| {
        state.read_with(vcx, |s, _| s.repositories.roots[0].merge_in_progress)
    });
    fs::rename(&late, &message).unwrap();
    click(&mut vcx, "scm-commit");
    wait_until(&mut vcx, "the merge is committed with its message", |vcx| {
        state.read_with(vcx, |s, _| {
            s.repositories.roots[0].recent_commits[0].subject == "Merge branch 'later'"
        })
    });
}

#[gpui::test]
fn an_unchanged_merge_message_gives_way_to_the_next_merge(cx: &mut TestAppContext) {
    let (_base, repo, rt, pid, _, state, mut vcx) =
        setup_repo_workbench(cx, "next-merge", &[("a.txt", "one\n")]);
    let start_merge = |branch: &str| {
        git(&repo, &["checkout", "-qb", branch, "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", branch]);
        git(&repo, &["checkout", "-q", "main"]);
        git(&repo, &["merge", "-q", "--no-ff", "--no-commit", branch]);
    };
    let shows = |vcx: &mut VisualTestContext, message: &str| {
        wait_until(vcx, message, |vcx| {
            click(vcx, "scm-message");
            vcx.simulate_keystrokes("secondary-a secondary-c");
            let shown = vcx.read_from_clipboard().and_then(|item| item.text());
            shown.as_deref() == Some(message)
        });
    };
    start_merge("clash");
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    shows(&mut vcx, "Merge branch 'clash'");

    git(&repo, &["commit", "-qm", "finished elsewhere"]);
    start_merge("side");
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    shows(&mut vcx, "Merge branch 'side'");
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    let saved = |body: &str| {
        let rows = rt.settings().unsent_work().unwrap();
        rows.iter().any(|row| row.body.as_deref() == Some(body))
    };
    assert!(
        !saved("Merge branch 'side'"),
        "Git offers it again after a restart"
    );

    vcx.simulate_input("Typed by a person");
    git(&repo, &["commit", "-qm", "finished elsewhere"]);
    start_merge("last");
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    shows(&mut vcx, "Typed by a person");
    assert!(saved("Typed by a person"));
}

#[gpui::test]
fn git_discard_preserves_dirty_buffer_and_in_flight_edits_with_conflict_guard(
    cx: &mut TestAppContext,
) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(
        cx,
        "dirty-preserve",
        &[
            ("notes.txt", "committed line\n"),
            ("race.txt", "race committed\n"),
            ("save_race.txt", "base\n"),
        ],
    );
    fs::write(repo.join("notes.txt"), "disk modified line\n").unwrap();
    fs::write(repo.join("race.txt"), "race modified\n").unwrap();
    fs::write(repo.join("save_race.txt"), "v1").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    let notes = resource(&root_id, "notes.txt");
    let race = resource(&root_id, "race.txt");
    let save_race = resource(&root_id, "save_race.txt");

    state.update(&mut vcx, |s, cx| s.open_file_tab(notes.clone(), cx));
    wait_until(&mut vcx, "notes initial disk edit loaded", |vcx| {
        read_active_editor_text(vcx) == "disk modified line\n"
    });
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("home U N S A V E D _ ");
    settle(&mut vcx);
    let dirty_text = read_active_editor_text(&mut vcx);
    assert!(dirty_text.contains("UNSAVED_"));
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    let prev_rev = state.read_with(&vcx, |s, _| s.git_revision);
    click_discard_row(&mut vcx, &root_id, "notes.txt");
    assert_eq!(
        fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "disk modified line\n"
    );
    rt.git_mutate_file(&pid, &notes, GitFileMutationAction::Discard)
        .expect("discard notes on disk");
    wait_until(
        &mut vcx,
        "git revision advanced after dirty discard",
        |vcx| state.read_with(vcx, |s, _| s.git_revision != prev_rev),
    );
    assert_eq!(
        fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "committed line\n"
    );
    let_disk_work_end(&mut vcx);
    assert_eq!(read_active_editor_text(&mut vcx), dirty_text);
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));
    let on_disk = repo.join("notes.txt");
    let steps = [
        (None, true),
        (Some("disk modified line\n"), false),
        (Some("committed line\n"), true),
    ];
    for (text, shows_bar) in steps {
        match text {
            Some(text) => fs::write(&on_disk, text).unwrap(),
            None => fs::remove_file(&on_disk).unwrap(),
        }
        state.update(&mut vcx, |s, cx| {
            s.git_revision = s.git_revision.wrapping_add(1);
            cx.notify();
        });
        wait_until(&mut vcx, "the bar follows the file", |vcx| {
            vcx.debug_bounds("code-overwrite-disk").is_some() == shows_bar
        });
    }
    assert_eq!(read_active_editor_text(&mut vcx), dirty_text);

    state.update(&mut vcx, |s, _| s.toasts.clear());
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("secondary-s");
    wait_until(
        &mut vcx,
        "save conflict toast on dirty post-discard save",
        |vcx| {
            state.read_with(vcx, |s, _| {
                s.toasts
                    .iter()
                    .any(|t| t.is_error && t.message.contains("Save conflict"))
            })
        },
    );
    assert!(vcx.debug_bounds("code-overwrite-disk").is_some());
    assert_eq!(
        fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "committed line\n"
    );
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    state.update(&mut vcx, |s, cx| s.open_file_tab(race.clone(), cx));
    wait_until(&mut vcx, "race initial disk edit loaded", |vcx| {
        read_active_editor_text(vcx) == "race modified\n"
    });
    focus_code_editor(&mut vcx);
    rt.git_mutate_file(&pid, &race, GitFileMutationAction::Discard)
        .expect("discard race on disk");
    state.update(&mut vcx, |s, cx| {
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("end X");
    let_disk_work_end(&mut vcx);
    let race_dirty = read_active_editor_text(&mut vcx);
    assert_eq!(
        race_dirty, "race modified\nX",
        "in-flight sync must not clobber edit started mid-sync"
    );
    assert!(tab_is_dirty(&state, &mut vcx, "race.txt"));
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("end backspace");
    wait_until(&mut vcx, "undo back to clean retries stale reload", |vcx| {
        read_active_editor_text(vcx) == "race committed\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "race.txt"));

    state.update(&mut vcx, |s, cx| s.open_file_tab(save_race, cx));
    wait_until(&mut vcx, "save_race initial content loaded", |vcx| {
        read_active_editor_text(vcx) == "v1"
    });
    focus_code_editor(&mut vcx);
    state.update(&mut vcx, |s, cx| {
        s.toasts.clear();
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("end _ v 2");
    let prev_save_rev = state.read_with(&vcx, |s, _| s.editor_save_revision);
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "save_race D1 saved", |vcx| {
        state.read_with(vcx, |s, _| s.editor_save_revision != prev_save_rev)
    });
    let_disk_work_end(&mut vcx);
    assert_eq!(read_active_editor_text(&mut vcx), "v1_v2");
    assert_eq!(
        fs::read_to_string(repo.join("save_race.txt")).unwrap(),
        "v1_v2"
    );
    assert!(!tab_is_dirty(&state, &mut vcx, "save_race.txt"));
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("end _ v");
    let prev_save_rev = state.read_with(&vcx, |s, _| s.editor_save_revision);
    let save = if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    vcx.update(|window, cx| {
        for overtaken_key in [save, "3"] {
            window.dispatch_keystroke(Keystroke::parse(overtaken_key).unwrap(), cx);
        }
    });
    wait_until(&mut vcx, "follow-up clean save succeeds after D1", |vcx| {
        state.read_with(vcx, |s, _| s.editor_save_revision != prev_save_rev)
    });
    assert_eq!(
        fs::read_to_string(repo.join("save_race.txt")).unwrap(),
        "v1_v2_v3"
    );
    assert!(
        !state.read_with(&vcx, |s, _| s.toasts.iter().any(|t| t.is_error)),
        "follow-up Save after sync-vs-save race must succeed without false conflict"
    );
}

#[gpui::test]
fn replace_uses_current_matches_and_moves_on(cx: &mut TestAppContext) {
    let (_base, repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "replace", &[("pets.txt", "cat dog cat\n")]);
    let pets = resource(&root_id, "pets.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(pets, cx));
    wait_until(&mut vcx, "pets loaded", |vcx| {
        read_active_editor_text(vcx) == "cat dog cat\n"
    });
    vcx.simulate_keystrokes(REPLACE);
    settle(&mut vcx);
    vcx.simulate_keystrokes("c a t");
    settle(&mut vcx);

    fs::write(repo.join("pets.txt"), "a cat, a cat\n").unwrap();
    state.update(&mut vcx, |s, cx| {
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    wait_until(&mut vcx, "pets reloaded", |vcx| {
        read_active_editor_text(vcx) == "a cat, a cat\n"
    });
    click(&mut vcx, "code-replace-all");
    assert!(vcx.debug_bounds("code-tab-cursor-2-1").is_some());
    assert_eq!(read_active_editor_text(&mut vcx), "a , a \n");
    vcx.simulate_keystrokes("secondary-z");
    assert_eq!(read_active_editor_text(&mut vcx), "a cat, a cat\n");
    vcx.executor().advance_clock(Duration::from_millis(200));
    settle(&mut vcx);

    vcx.simulate_keystrokes("up home z");
    let button = vcx.debug_bounds("code-replace-one").unwrap();
    let replacement = button.center() - point(button.size.width, px(0.0));
    vcx.simulate_click(replacement, Modifiers::default());
    vcx.simulate_keystrokes("c a t s");
    for _ in ["shows the match", "replaces it", "replaces the next one"] {
        click(&mut vcx, "code-replace-one");
    }
    assert_eq!(read_active_editor_text(&mut vcx), "za cats, a cats\n");
}

#[gpui::test]
fn the_menus_save_undo_and_close_the_open_file(cx: &mut TestAppContext) {
    let (_base, repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "menus", &[("a.txt", "one\n"), ("b.txt", "b\n")]);
    let vcx = &mut vcx;
    state.update(vcx, |s, cx| {
        s.open_file_tab(resource(&root_id, "a.txt"), cx);
    });
    focus_code_editor(vcx);
    let on_disk = || fs::read_to_string(repo.join("a.txt")).unwrap();
    let pick = |vcx: &mut VisualTestContext, entry| {
        click(vcx, "editor-menu-file");
        click(vcx, entry);
    };

    vcx.simulate_keystrokes("f10");
    settle(vcx);
    vcx.simulate_input("typed into the menu");
    state.read_with(vcx, |s, _| assert!(!s.editor_tabs[0].is_unsaved()));
    vcx.simulate_keystrokes("escape");
    vcx.simulate_input("two ");
    vcx.simulate_keystrokes("f10");
    settle(vcx);
    vcx.simulate_keystrokes("ctrl-z ctrl-a ctrl-x ctrl-backspace f10");
    settle(vcx);
    for _ in 0..2 {
        right_click(vcx, "editor-tab-left-0");
    }
    vcx.simulate_keystrokes("ctrl-z ctrl-a ctrl-x escape");
    settle(vcx);
    pick(vcx, "editor-menu-Save");
    wait_until(vcx, "the file is saved", |_| on_disk().contains("two "));
    click(vcx, "editor-menu-file");
    vcx.simulate_keystrokes("right enter");
    settle(vcx);
    assert_eq!(read_active_editor_text(vcx), "one\n", "Edit, Undo");
    pick(vcx, "editor-menu-Save All");
    wait_until(vcx, "all files are saved", |_| on_disk() == "one\n");

    let open_tabs = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| {
            let ids = s.editor_tabs.iter().map(|tab| tab.id.clone());
            ids.collect::<Vec<_>>()
        })
    };
    let is_unsaved = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| s.editor_tabs.iter().any(EditorTab::is_unsaved))
    };
    let before = open_tabs(vcx);
    vcx.simulate_input("three ");
    state.update(vcx, |s, cx| {
        s.run_side_command(SideCommand::SplitRight, cx);
        s.open_file_tab(resource(&root_id, "b.txt"), cx);
        s.select_editor_tab(before[0].clone(), cx);
    });
    settle(vcx);
    vcx.simulate_keystrokes("secondary-w");
    settle(vcx);
    assert!(!is_unsaved(vcx));
    vcx.simulate_keystrokes("ctrl-shift-t");
    settle(vcx);
    assert!(is_unsaved(vcx), "still unsaved on the other side");
    for _ in 0..2 {
        pick(vcx, "editor-menu-Close All Tabs");
    }
    click(vcx, "editor-close-discard");
    wait_until(vcx, "closed without saving", |vcx| {
        open_tabs(vcx).is_empty()
    });
    vcx.simulate_keystrokes("ctrl-shift-t");
    settle(vcx);
    assert_eq!(open_tabs(vcx), before);
    assert!(!is_unsaved(vcx));
}

#[gpui::test]
fn find_narrows_by_case_word_and_pattern_and_replaces_with_groups(cx: &mut TestAppContext) {
    let text = "Session session sessions\nsave(a) save(b)\n";
    let (_base, _repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "find-modes", &[("session.txt", text)]);
    let file = resource(&root_id, "session.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    wait_until(&mut vcx, "session loaded", |vcx| {
        read_active_editor_text(vcx) == text
    });
    vcx.simulate_keystrokes(REPLACE);
    vcx.simulate_input("session");
    settle(&mut vcx);
    let button = vcx.debug_bounds("code-replace-one").unwrap();
    let replacement = button.center() - point(button.size.width, px(0.0));
    vcx.simulate_click(replacement, Modifiers::default());
    vcx.simulate_input("X");

    for (mode, replaced) in [
        (None, "X X Xs\n"),
        (Some("code-find-case"), "Session X Xs\n"),
        (Some("code-find-word"), "Session X sessions\n"),
    ] {
        if let Some(mode) = mode {
            click(&mut vcx, mode);
        }
        click(&mut vcx, "code-replace-all");
        let line = read_active_editor_text(&mut vcx);
        assert!(line.starts_with(replaced), "{mode:?}: {line}");
        vcx.simulate_keystrokes("secondary-z");
        vcx.executor().advance_clock(Duration::from_millis(200));
        assert_eq!(read_active_editor_text(&mut vcx), text);
    }

    click(&mut vcx, "code-find-regex");
    vcx.simulate_keystrokes(REPLACE);
    vcx.simulate_input("save\\(");
    vcx.simulate_input("(");
    settle(&mut vcx);
    click(&mut vcx, "code-replace-all");
    assert_eq!(read_active_editor_text(&mut vcx), text);
    vcx.simulate_keystrokes(REPLACE);
    vcx.simulate_keystrokes("end backspace");
    vcx.simulate_input("(\\w)\\)");
    settle(&mut vcx);
    vcx.simulate_keystrokes(REPLACE);
    settle(&mut vcx);
    vcx.simulate_click(replacement, Modifiers::default());
    vcx.simulate_keystrokes("end backspace");
    vcx.simulate_input("load($1)");
    click(&mut vcx, "code-replace-one");
    assert_eq!(
        read_active_editor_text(&mut vcx),
        "Session session sessions\nload(a) save(b)\n"
    );
}

#[gpui::test]
fn a_folder_is_discarded_and_the_rest_committed_from_source_control(cx: &mut TestAppContext) {
    let files = [("src/old.txt", "one\n"), ("keep.txt", "one\n")];
    let (base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(cx, "scm", &files);
    fs::write(repo.join("src/old.txt"), "two\n").unwrap();
    for new in ["src/gone.txt", "src/new.txt"] {
        fs::write(repo.join(new), "new\n").unwrap();
    }
    fs::write(repo.join("keep.txt"), "two\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let new_file = resource(&root_id, "src/new.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(new_file, cx));
    settle(&mut vcx);
    fs::remove_file(repo.join("src/gone.txt")).unwrap();
    click_discard_row(&mut vcx, &root_id, "src/");
    let folder: &str = format!("scm-changes-{root_id}:src/").leak();
    wait_until(&mut vcx, "the folder is as before", |vcx| {
        !repo.join("src/new.txt").exists() && vcx.debug_bounds(folder).is_none()
    });
    state.read_with(&vcx, |s, _| {
        assert!(s.editor_tabs.is_empty());
        let mut said = s.toasts.iter().map(|toast| &toast.message);
        assert!(said.any(|message| message.starts_with("Moved src/new.txt")));
    });
    assert_eq!(
        fs::read_to_string(repo.join("src/old.txt")).unwrap(),
        "one\n"
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("nowhere", repo.join("link.txt")).unwrap();
        refresh_git_state(&rt, &pid, &state, &mut vcx);
        click_discard_row(&mut vcx, &root_id, "link.txt");
        wait_until(&mut vcx, "the refusal", |vcx| {
            state.read_with(vcx, |s, _| s.toasts.iter().any(|toast| toast.is_error))
        });
        fs::remove_file(repo.join("link.txt")).unwrap();
        refresh_git_state(&rt, &pid, &state, &mut vcx);
        state.update(&mut vcx, |s, _| s.toasts.clear());
    }

    let remote = base.join("remote.git");
    git(&base, &["init", "--bare", "remote.git"]);
    git(&repo, &["remote", "add", "origin", "../remote.git"]);
    click(&mut vcx, "scm-group-changes");
    click(&mut vcx, "scm-group-changes");
    for _ in ["Discard All Changes", "Stage All Changes"] {
        vcx.update(|window, cx| window.focus_next(cx));
        settle(&mut vcx);
    }
    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    wait_until(&mut vcx, "the change is staged", |vcx| {
        assert!(vcx.debug_bounds("scm-question-ok").is_none());
        state.read_with(vcx, |s, _| {
            assert!(
                !s.toasts.iter().any(|toast| toast.is_error),
                "{:?}",
                s.toasts
            );
        });
        vcx.debug_bounds("scm-group-staged").is_some()
    });
    click(&mut vcx, "scm-commit");
    vcx.simulate_input("Second");
    vcx.simulate_keystrokes("enter");
    vcx.simulate_input("line");
    vcx.simulate_keystrokes("secondary-enter");
    let last_is = |vcx: &mut VisualTestContext, subject: &str| {
        state.read_with(vcx, |s, _| {
            s.repositories.roots[0].recent_commits[0].subject == subject
        })
    };
    wait_until(&mut vcx, "both lines are the message", |vcx| {
        last_is(vcx, "Second line")
    });
    assert!(vcx.debug_bounds("scm-group-staged").is_none());

    second_click(&mut vcx, "scm-commit");
    let pushed = || remote.join("refs/heads/main").exists();
    assert!(!pushed());

    click(&mut vcx, "scm-message");
    vcx.simulate_input("Reworded");
    click(&mut vcx, "scm-commit-menu-button");
    vcx.simulate_keystrokes("down enter");
    settle(&mut vcx);
    assert!(last_is(&mut vcx, "Second line"));
    click(&mut vcx, "scm-question-ok");
    wait_until(&mut vcx, "the last commit has the new message", |vcx| {
        last_is(vcx, "Reworded")
    });
    click(&mut vcx, format!("scm-more-button-{root_id}").leak());
    click(&mut vcx, "scm-undo-commit");
    wait_until(&mut vcx, "its file is staged again", |vcx| {
        vcx.debug_bounds("scm-group-staged").is_some()
    });
    assert!(!last_is(&mut vcx, "Reworded"));
    click(&mut vcx, "scm-commit-menu-button");
    vcx.simulate_keystrokes("end up enter");
    wait_until(&mut vcx, "its message was back and it is pushed", |vcx| {
        last_is(vcx, "Reworded") && pushed()
    });

    git(&repo, &["commit", "--allow-empty", "-m", "Third"]);
    let is_pushed = || {
        let head = |git_dir: &Path| fs::read_to_string(git_dir.join("refs/heads/main")).unwrap();
        head(&remote) == head(&repo.join(".git"))
    };
    for (upstream, subject) in [("main", "Third"), ("--unset-upstream", "Fourth")] {
        refresh_git_state(&rt, &pid, &state, &mut vcx);
        assert!(!is_pushed());
        click(&mut vcx, "editor-status-sync");
        wait_until(&mut vcx, "the status bar sent the commit", |_| is_pushed());
        wait_until(&mut vcx, "sending is over", |vcx| last_is(vcx, subject));
        if upstream == "main" {
            git(&repo, &["branch", "--unset-upstream"]);
            git(&repo, &["commit", "--allow-empty", "-m", "Fourth"]);
        }
    }

    state.update(&mut vcx, |s, cx| {
        s.save_editor_setting("git.enableSmartCommit", true.into(), cx);
        s.save_editor_setting("git.confirmSync", true.into(), cx);
    });
    fs::write(repo.join("keep.txt"), "three\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    click(&mut vcx, "scm-message");
    vcx.simulate_input("Smart");
    click(&mut vcx, "scm-commit-menu-button");
    vcx.simulate_keystrokes("end enter");
    wait_until(&mut vcx, "all is committed and Sync asks first", |vcx| {
        last_is(vcx, "Smart") && vcx.debug_bounds("scm-question-ok").is_some()
    });
    let is_ahead = |vcx: &mut VisualTestContext| {
        state.read_with(vcx, |s, _| s.repositories.roots[0].ahead > 0)
    };
    assert!(is_ahead(&mut vcx));
    click(&mut vcx, "scm-question-ok");
    wait_until(&mut vcx, "the commit is pushed", |vcx| !is_ahead(vcx));

    for index in 0..301 {
        fs::write(repo.join(format!("many-{index}.txt")), "many\n").unwrap();
    }
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let said = |vcx: &VisualTestContext, words: &str| {
        state.read_with(vcx, |s, _| {
            s.toasts.iter().any(|t| t.message.contains(words))
        })
    };
    click(&mut vcx, "scm-changes-all");
    wait_until(&mut vcx, "all files are staged", |vcx| {
        vcx.debug_bounds("scm-group-changes").is_none()
    });
    click(&mut vcx, "scm-staged-all");
    wait_until(&mut vcx, "no file is staged", |vcx| {
        vcx.debug_bounds("scm-group-staged").is_none()
    });
    click(&mut vcx, "scm-message");
    vcx.simulate_input("Many");
    vcx.simulate_keystrokes("secondary-enter");
    wait_until(&mut vcx, "every file is committed", |vcx| {
        last_is(vcx, "Many") && vcx.debug_bounds("scm-group-changes").is_none()
    });
    assert!(said(&vcx, "Committed all changes"));
}

#[gpui::test]
fn recent_commits_stay_open_after_a_copy_and_lead_back(cx: &mut TestAppContext) {
    let (_base, _repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "commits", &[("a.txt", "one\n")]);
    wait_until(&mut vcx, "the commits are loaded", |vcx| {
        state.read_with(vcx, |s, _| {
            let root = s.repositories.roots.first();
            root.is_some_and(|root| !root.recent_commits.is_empty())
        })
    });
    let sha = state.read_with(&vcx, |s, _| {
        s.repositories.roots[0].recent_commits[0].sha.clone()
    });
    let before = vcx.update(|window, cx| window.focused(cx));
    click(&mut vcx, format!("scm-more-button-{root_id}").leak());
    click(&mut vcx, "scm-m-commits");
    click(&mut vcx, "scm-rc-0");
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_ref(), Some(&sha));
    assert!(vcx.debug_bounds("scm-rc-0").is_some());

    click(&mut vcx, "scm-commits-back");
    assert!(vcx.debug_bounds("scm-rc-0").is_none());
    click(&mut vcx, "scm-m-commits");
    vcx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    vcx.simulate_keystrokes("end enter");
    let keystroke = Keystroke::parse("enter").unwrap();
    vcx.simulate_event(KeyUpEvent { keystroke });
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(sha), "the list has the keyboard");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("scm-rc-0").is_none());
    assert!(vcx.debug_bounds("scm-m-commits").is_none());
    assert_eq!(vcx.update(|window, cx| window.focused(cx)), before);
}

#[gpui::test]
fn a_stash_waits_for_unsaved_text_and_brings_back_new_files(cx: &mut TestAppContext) {
    let files = [("app.txt", "one\n")];
    let (_base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(cx, "stash", &files);
    fs::write(repo.join("app.txt"), "two\n").unwrap();
    fs::write(repo.join("new.txt"), "new\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let app = resource(&root_id, "app.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(app, cx));
    settle(&mut vcx);
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("home x");
    settle(&mut vcx);
    let stash = |vcx: &mut VisualTestContext| {
        click(vcx, "scm-stash");
        vcx.simulate_input("Half done");
        vcx.simulate_keystrokes("enter");
        settle(vcx);
    };
    stash(&mut vcx);
    assert!(repo.join("new.txt").exists());
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("backspace");
    settle(&mut vcx);
    assert!(!tab_is_dirty(&state, &mut vcx, "app.txt"));
    let new_file = if cfg!(target_os = "macos") {
        "cmd-n"
    } else {
        "ctrl-n"
    };
    vcx.simulate_keystrokes(new_file);
    settle(&mut vcx);
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("y");
    settle(&mut vcx);
    assert!(tab_is_dirty(&state, &mut vcx, "untitled://Untitled-1"));
    stash(&mut vcx);
    let app_is = |text: &str| fs::read_to_string(repo.join("app.txt")).unwrap() == text;
    wait_until(&mut vcx, "the folder is clean", |_| {
        app_is("one\n") && !repo.join("new.txt").exists()
    });
    click(&mut vcx, "scm-part-Stashes");
    wait_until(&mut vcx, "the stash is listed", |vcx| {
        vcx.debug_bounds("scm-stash-row").is_some()
    });
    click(&mut vcx, "scm-stash-apply");
    wait_until(&mut vcx, "both files are back", |_| {
        app_is("two\n") && repo.join("new.txt").exists()
    });
    click(&mut vcx, "scm-stash-drop");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("scm-question-ok").is_none());
    click(&mut vcx, "scm-stash-drop");
    assert!(vcx.debug_bounds("scm-stash-row").is_some());
    click(&mut vcx, "scm-question-ok");
    wait_until(&mut vcx, "the stash is gone", |vcx| {
        vcx.debug_bounds("scm-stash-row").is_none()
    });
    assert!(app_is("two\n"));
}

#[gpui::test]
fn quitting_asks_while_git_writes_and_says_when_it_is_done(cx: &mut TestAppContext) {
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "quit", &[("app.txt", "one\n")]);
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/repo.git", server.local_addr().unwrap());
    git(&repo, &["remote", "add", "origin", &url]);
    git(&repo, &["commit", "--allow-empty", "-m", "newer"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["reset", "--hard", "HEAD~1"]);
    git(&repo, &["branch", "-u", "origin/main"]);
    let runtime = rt.clone();
    let pull = std::thread::spawn(move || runtime.git_pull(&pid, &root_id));
    server.set_nonblocking(true).unwrap();
    let mut silent_remote = None;
    wait_until(&mut vcx, "Git asks the remote", |_| {
        silent_remote = server.accept().ok();
        silent_remote.is_some()
    });
    vcx.update(|window, cx| {
        handle_explicit_quit(&state, window, cx);
    });
    let question = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| {
            assert_eq!(s.overlay, Some(ActiveOverlay::ConfirmQuit));
            let is_writing = s.runtime.running_git_writers() > 0;
            confirm_quit_text_with_terminals(0, 0, is_writing, &s.unsaved_files(), false)
        })
    };
    let (title, detail) = question(&vcx);
    assert_eq!(title, "Git is still working");
    assert!(detail.contains("half changed"), "{detail}");
    drop((server, silent_remote));
    assert!(pull.join().unwrap().is_err());
    state.update(&mut vcx, |_, cx| cx.notify());
    settle(&mut vcx);
    assert_eq!(question(&vcx).0, "The work has finished");
}

fn said(state: &gpui::Entity<WorkbenchState>, vcx: &VisualTestContext) -> Vec<String> {
    let words = |s: &WorkbenchState| s.toasts.iter().map(|it| it.message.to_string()).collect();
    state.read_with(vcx, |s, _| words(s))
}

#[gpui::test]
fn the_branch_in_the_status_bar_creates_switches_and_deletes(cx: &mut TestAppContext) {
    let files = [("app.txt", "one\n")];
    let (_base, repo, _rt, _, _, state, mut vcx) = setup_repo_workbench(cx, "branch", &files);
    let branch_is = |vcx: &mut VisualTestContext, name: &str| {
        state.read_with(vcx, |s, _| {
            let root = s.repositories.roots.first();
            root.and_then(|root| root.branch.as_deref()) == Some(name)
        })
    };
    let pick = |vcx: &mut VisualTestContext, typed: &[&str]| {
        click(vcx, "editor-status-branch");
        for text in typed {
            vcx.simulate_input(text);
            vcx.simulate_keystrokes("enter");
            vcx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
            vcx.executor().advance_clock(Duration::from_millis(50));
            settle(vcx);
        }
    };
    wait_until(&mut vcx, "Git has answered", |vcx| branch_is(vcx, "main"));
    pick(&mut vcx, &["new-idea"]);
    wait_until(&mut vcx, "the typed branch is open", |vcx| {
        branch_is(vcx, "new-idea")
    });
    pick(&mut vcx, &["from", "main", "bad name"]);
    assert!(state.read_with(&vcx, |s, _| s.overlay.is_some()));
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    pick(&mut vcx, &["from", "main", "topic"]);
    wait_until(&mut vcx, "the new branch is open", |vcx| {
        branch_is(vcx, "topic")
    });
    git(&repo, &["commit", "--allow-empty", "-m", "only here"]);
    pick(&mut vcx, &["main"]);
    wait_until(&mut vcx, "main is open again", |vcx| branch_is(vcx, "main"));

    let topic = repo.join(".git/refs/heads/topic");
    pick(&mut vcx, &["delete", "topic"]);
    wait_until(&mut vcx, "deleting was refused", |vcx| {
        state.read_with(vcx, |s, _| {
            s.toasts
                .iter()
                .any(|toast| toast.message.contains("not merged"))
        })
    });
    assert!(topic.exists());
    git(&repo, &["merge", "--ff-only", "topic"]);
    pick(&mut vcx, &["delete", "topic"]);
    eprintln!("Sage said: {:?}", said(&state, &vcx));
    wait_until(&mut vcx, "the merged branch is gone", |_| !topic.exists());
}

#[gpui::test]
fn a_refused_branch_name_stays_in_its_field(cx: &mut TestAppContext) {
    const PROBLEM: &str = "br-create-problem-primary";
    let files = [("app.txt", "one\n")];
    let (_base, repo, rt, pid, _, state, mut vcx) = setup_repo_workbench(cx, "named", &files);
    let vcx = &mut vcx;
    refresh_git_state(&rt, &pid, &state, vcx);
    state.update(vcx, |s, cx| s.set_window_mode(Agent, cx));
    settle(vcx);
    click(vcx, "comp-foot-branch-primary");
    click(vcx, "br-new-primary");
    vcx.simulate_input("bad name..");
    vcx.simulate_keystrokes("enter");
    wait_until(vcx, "the reason", |vcx| vcx.debug_bounds(PROBLEM).is_some());
    vcx.simulate_keystrokes("backspace backspace");
    settle(vcx);
    assert!(vcx.debug_bounds(PROBLEM).is_none());
    vcx.simulate_keystrokes("left left left left left delete enter");
    wait_until(vcx, "the corrected name", |_| {
        repo.join(".git/refs/heads/badname").exists()
    });
    wait_until(vcx, "the menu closes", |vcx| {
        vcx.debug_bounds("br-popover-primary").is_none()
    });
    state.read_with(vcx, |s, _| {
        assert!(s.pending_send_turns.is_empty() && s.composer_drafts.is_empty());
    });
}

#[gpui::test]
fn a_branch_picked_while_git_works_is_not_dropped_without_a_word(cx: &mut TestAppContext) {
    let files = [("app.txt", "one\n")];
    let (_base, repo, _rt, _, _, state, mut vcx) = setup_repo_workbench(cx, "busy", &files);
    wait_until(&mut vcx, "Git has answered", |vcx| {
        state.read_with(vcx, |s, _| !s.repositories.roots.is_empty())
    });
    click(&mut vcx, "editor-status-branch");
    vcx.simulate_input("new-idea");
    settle(&mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    let row = vcx.debug_bounds("quick-open-0").unwrap().center();
    let (button, click_count) = (MouseButton::Left, 1);
    let (down, up) = (
        gpui::MouseDownEvent {
            button,
            position: row,
            click_count,
            ..Default::default()
        },
        gpui::MouseUpEvent {
            button,
            position: row,
            click_count,
            ..Default::default()
        },
    );
    vcx.update(|window, cx| {
        for _ in 0..2 {
            window.dispatch_event(gpui::PlatformInput::MouseDown(down.clone()), cx);
            window.dispatch_event(gpui::PlatformInput::MouseUp(up.clone()), cx);
        }
    });
    let new_branch = repo.join(".git/refs/heads/new-idea");
    wait_until(&mut vcx, "the first pick is done", |_| new_branch.exists());
    let said = said(&state, &vcx);
    let is_told = |words: &String| words.starts_with("Git is still working");
    assert!(said.iter().any(is_told), "{said:?}");
}

#[gpui::test]
fn delete_in_the_search_results_leaves_out_one_match_and_not_the_text(cx: &mut TestAppContext) {
    let long_line = format!("foo foo {}\n", "wide ".repeat(40));
    let files = [("a.txt", long_line.as_str())];
    let (_base, _, _rt, _, root_id, state, mut vcx) = setup_repo_workbench(cx, "search", &files);
    vcx.simulate_keystrokes(SEARCH);
    settle(&mut vcx);
    vcx.simulate_input("foo");
    vcx.executor().advance_clock(Duration::from_millis(200));
    let [first, second] =
        [1, 5].map(|column| &*format!("search-match-{root_id}:a.txt:1:{column}").leak());
    wait_until(&mut vcx, "both matches of the line", |vcx| {
        vcx.debug_bounds(first).is_some() && vcx.debug_bounds(second).is_some()
    });
    click(&mut vcx, second);
    wait_until(&mut vcx, "the file at the match", |vcx| {
        vcx.debug_bounds("code-tab-cursor-1-5").is_some()
    });
    vcx.simulate_keystrokes("delete");
    settle(&mut vcx);
    assert!(vcx.debug_bounds(first).is_some());
    assert!(vcx.debug_bounds(second).is_none());
    assert!(!tab_is_dirty(&state, &mut vcx, "a.txt"));
}

#[gpui::test]
fn replace_in_files_leaves_out_what_was_dismissed_unsaved_or_changed_and_can_be_undone(
    cx: &mut TestAppContext,
) {
    let files = [
        ("a.txt", "one foo\r\nfoo two\r\n"),
        ("changed.txt", "foo\n"),
        ("unsaved.txt", "foo\n"),
        ("read-only.txt", "foo\n"),
    ];
    let (_base, repo, _rt, _, root_id, state, mut vcx) = setup_repo_workbench(cx, "files", &files);
    let on_disk = |name: &str| fs::read_to_string(repo.join(name)).unwrap();
    let mut read_only = fs::metadata(repo.join("read-only.txt"))
        .unwrap()
        .permissions();
    read_only.set_readonly(true);
    fs::set_permissions(repo.join("read-only.txt"), read_only).unwrap();
    let unsaved = resource(&root_id, "unsaved.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(unsaved, cx));
    focus_code_editor(&mut vcx);
    vcx.simulate_input("typed ");
    wait_until(&mut vcx, "the typed text is unsaved", |vcx| {
        tab_is_dirty(&state, vcx, "unsaved.txt")
    });

    vcx.simulate_keystrokes(SEARCH);
    settle(&mut vcx);
    vcx.simulate_input("foo");
    vcx.executor().advance_clock(Duration::from_millis(200));
    let first: &'static str = format!("search-match-{root_id}:a.txt:1:5").leak();
    wait_until(&mut vcx, "the results", |vcx| {
        vcx.debug_bounds(first).is_some()
    });
    click(&mut vcx, first);
    click(&mut vcx, format!("dismiss-{first}").leak());
    assert!(vcx.debug_bounds(first).is_none());
    state.update(&mut vcx, |s, cx| {
        s.run_side_command(SideCommand::SplitRight, cx);
    });
    settle(&mut vcx);
    fs::write(repo.join("changed.txt"), "foo changed\n").unwrap();

    click(&mut vcx, "search-toggle-replace");
    vcx.simulate_input("bar");
    vcx.simulate_keystrokes(REPLACE_ALL);
    settle(&mut vcx);
    assert_eq!(on_disk("a.txt"), files[0].1, "it asks first");
    click(&mut vcx, "search-replace-confirm");
    wait_until(&mut vcx, "the skipped files are named", |vcx| {
        [
            "search-skipped-changed.txt",
            "search-skipped-unsaved.txt",
            "search-skipped-read-only.txt",
        ]
        .into_iter()
        .all(|skipped| vcx.debug_bounds(skipped).is_some())
    });
    assert_eq!(on_disk("a.txt"), "one foo\r\nbar two\r\n");
    assert_eq!(on_disk("changed.txt"), "foo changed\n");
    assert_eq!(on_disk("unsaved.txt"), "foo\n");
    wait_until(&mut vcx, "the open file shows the new text", |vcx| {
        read_active_editor_text(vcx).contains("bar two")
    });
    vcx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    vcx.simulate_keystrokes("f6");
    settle(&mut vcx);
    vcx.simulate_keystrokes("secondary-a secondary-c");
    let other_side = vcx.read_from_clipboard().and_then(|item| item.text());
    assert!(other_side.is_some_and(|text| text.contains("bar two")));

    focus_code_editor(&mut vcx);
    vcx.simulate_input("x");
    click(&mut vcx, "search-undo-replace");
    wait_until(&mut vcx, "the unsaved file is left out", |vcx| {
        vcx.debug_bounds("search-skipped-a.txt").is_some()
    });
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("secondary-z");
    settle(&mut vcx);
    let set_read_only = |read_only: bool| {
        let mut permissions = fs::metadata(repo.join("a.txt")).unwrap().permissions();
        permissions.set_readonly(read_only);
        fs::set_permissions(repo.join("a.txt"), permissions).unwrap();
    };
    set_read_only(true);
    click(&mut vcx, "search-undo-replace");
    wait_until(&mut vcx, "Undo is still offered", |vcx| {
        vcx.debug_bounds("search-skipped-a.txt").is_some()
            && vcx.debug_bounds("search-undo-replace").is_some()
    });
    set_read_only(false);
    click(&mut vcx, "search-undo-replace");
    wait_until(&mut vcx, "Undo puts the file back", |_| {
        on_disk("a.txt") == files[0].1
    });
    assert_eq!(on_disk("read-only.txt"), "foo\n");

    vcx.simulate_keystrokes(SEARCH);
    settle(&mut vcx);
    vcx.simulate_keystrokes(REPLACE_ALL);
    settle(&mut vcx);
    click(&mut vcx, "search-replace-confirm");
    wait_until(&mut vcx, "both matches are replaced", |_| {
        on_disk("a.txt") == "one bar\r\nbar two\r\n"
    });
    wait_until(&mut vcx, "Undo is offered", |vcx| {
        vcx.debug_bounds("search-undo-replace").is_some()
    });
    fs::write(repo.join("a.txt"), files[0].1).unwrap();
    click(&mut vcx, "search-undo-replace");
    wait_until(&mut vcx, "a changed file is not offered again", |vcx| {
        vcx.debug_bounds("search-skipped-a.txt").is_some()
            && vcx.debug_bounds("search-undo-replace").is_none()
    });
    vcx.executor().advance_clock(Duration::from_millis(200));

    wait_until(&mut vcx, "the results are back", |vcx| {
        vcx.debug_bounds(first).is_some()
    });
    let second: &'static str = format!("search-match-{root_id}:a.txt:2:1").leak();
    for (row, pause) in [(first, 300), (second, 0)] {
        let hovered = vcx.debug_bounds(row).unwrap().center();
        vcx.simulate_mouse_move(hovered, None, Modifiers::default());
        settle(&mut vcx);
        click(&mut vcx, format!("replace-{row}").leak());
        vcx.executor().advance_clock(Duration::from_millis(pause));
        settle(&mut vcx);
        let one_replaced = "one bar\r\nfoo two\r\n";
        assert_eq!(
            on_disk("a.txt"),
            one_replaced,
            "a double click replaces one"
        );
    }
}

#[gpui::test]
fn a_file_line_or_text_that_was_searched_opens_with_the_keyboard_in_the_file(
    cx: &mut TestAppContext,
) {
    let files = [
        ("notes.txt", "one\ntwo\nthree\n"),
        ("other.txt", "one\ntwo\n"),
    ];
    let (_base, _repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "notch-files", &files);
    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    wait_until(&mut vcx, "notes loaded", |vcx| {
        read_active_editor_text(vcx) == files[0].1
    });

    let is_open = |vcx: &mut VisualTestContext, name: &str| {
        state.read_with(vcx, |s, _| {
            s.overlay.is_none()
                && s.active_editor_file()
                    .is_some_and(|(_, file)| file.relative_path == name)
        })
    };
    let [go_to_file, go_to_line] = ["secondary-p", "secondary-g"];
    vcx.simulate_keystrokes(go_to_file);
    settle(&mut vcx);
    vcx.simulate_input("oth:2:1");
    vcx.simulate_keystrokes("enter");
    wait_until(&mut vcx, "other.txt opens", |vcx| {
        vcx.executor().advance_clock(Duration::from_millis(40));
        is_open(vcx, "other.txt")
    });
    settle(&mut vcx);
    vcx.simulate_input("X");
    assert_eq!(read_active_editor_text(&mut vcx), "one\nXtwo\n");

    vcx.simulate_keystrokes(go_to_file);
    settle(&mut vcx);
    vcx.simulate_keystrokes("enter");
    wait_until(&mut vcx, "the file before opens", |vcx| {
        vcx.executor().advance_clock(Duration::from_millis(40));
        is_open(vcx, "notes.txt")
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes(go_to_line);
    settle(&mut vcx);
    vcx.simulate_input("3");
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    vcx.simulate_input("Y");
    assert_eq!(read_active_editor_text(&mut vcx), "one\ntwo\nYthree\n");

    vcx.simulate_keystrokes(go_to_file);
    settle(&mut vcx);
    vcx.simulate_input("%TWO");
    vcx.simulate_keystrokes("down enter");
    settle(&mut vcx);
    vcx.executor().advance_clock(Duration::from_millis(200));
    wait_until(&mut vcx, "the text is found", |vcx| {
        state.read_with(vcx, |s, _| s.overlay.is_none())
    });
    settle(&mut vcx);
    vcx.simulate_input("Z\n\n");
    assert_eq!(read_active_editor_text(&mut vcx), "one\nZ\n\ntwo\nYthree\n");
}

#[gpui::test]
fn a_command_acts_on_the_open_file_and_a_held_enter_types_nothing(cx: &mut TestAppContext) {
    let (_base, repo, _rt, _pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "commands", &[("notes.txt", "one\n")]);
    let run = |vcx: &mut VisualTestContext, typed: &str| {
        vcx.simulate_keystrokes("f1");
        settle(vcx);
        vcx.simulate_input(typed);
        vcx.simulate_keystrokes("enter");
        settle(vcx);
        vcx.simulate_keystrokes("enter enter");
        vcx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").expect("a key"),
        });
        vcx.executor().advance_clock(Duration::from_millis(50));
        settle(vcx);
    };
    let overlay = |vcx: &mut VisualTestContext| state.read_with(vcx, |s, _| s.overlay);
    run(&mut vcx, "revert file");
    assert_eq!(overlay(&mut vcx), Some(ActiveOverlay::CommandPalette));
    vcx.simulate_keystrokes("escape");

    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    wait_until(&mut vcx, "notes loaded", |vcx| {
        read_active_editor_text(vcx) == "one\n"
    });
    vcx.simulate_input("two");
    run(&mut vcx, "save file");
    wait_until(&mut vcx, "the file is saved", |_| {
        fs::read_to_string(repo.join("notes.txt")).is_ok_and(|text| text == "two")
    });

    vcx.simulate_keystrokes(REPLACE);
    settle(&mut vcx);
    vcx.simulate_input("find me");
    run(&mut vcx, "select all");
    run(&mut vcx, "cut");
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("find me"));
    assert_eq!(read_active_editor_text(&mut vcx), "two");
    vcx.simulate_keystrokes("escape enter");
    settle(&mut vcx);
    assert_eq!(read_active_editor_text(&mut vcx), "\n");
}

#[gpui::test]
fn a_change_opened_from_its_bar_is_staged_or_undone_alone(cx: &mut TestAppContext) {
    let text = |top: &str, changed: &[usize]| -> String {
        let line = |n| match changed.contains(&n) {
            true => format!("new {n}\n"),
            false => format!("line {n}\n"),
        };
        top.to_owned() + &(1..=30).map(line).collect::<String>()
    };
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "bars", &[("alpha.txt", &text("", &[]))]);
    let file = repo.join("alpha.txt");
    fs::write(&file, text("top\n", &[])).unwrap();
    git(&repo, &["add", "."]);
    fs::write(&file, text("top\n", &[10, 20])).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let new_root = root_id.clone();
    let alpha = resource(&root_id, "alpha.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(alpha, cx));
    let staged = || {
        let show = Command::new("git")
            .current_dir(&repo)
            .args(["show", ":alpha.txt"])
            .output()
            .unwrap();
        String::from_utf8(show.stdout).unwrap()
    };
    let shown = |vcx: &mut VisualTestContext, selector: &'static str, open: bool| {
        wait_until(vcx, selector, |vcx| {
            vcx.debug_bounds(selector).is_some() == open
        });
    };

    shown(&mut vcx, "change-mark-2", true);
    click(&mut vcx, "change-mark-0");
    shown(&mut vcx, "change-peek-0", true);
    click(&mut vcx, "Stage Change");
    assert!(vcx.debug_bounds("change-peek-0").is_some());

    click(&mut vcx, "Show Next Change");
    shown(&mut vcx, "change-peek-1", true);
    click(&mut vcx, "Stage Change");
    shown(&mut vcx, "change-peek-1", false);
    assert_eq!(staged(), text("top\n", &[10]));

    vcx.simulate_keystrokes("alt-f5");
    shown(&mut vcx, "change-peek-2", true);
    click(&mut vcx, "Revert Change");
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("change-peek-undo").is_none());
    let icon = vcx.debug_bounds("Revert Change").unwrap().center();
    vcx.simulate_click(icon, Modifiers::default());
    settle(&mut vcx);
    vcx.simulate_click(icon, Modifiers::default());
    settle(&mut vcx);
    assert!(vcx.debug_bounds("change-peek-2").is_some(), "asked first");
    click(&mut vcx, "Revert Change");
    click(&mut vcx, "change-peek-undo");
    shown(&mut vcx, "change-peek-2", false);
    assert_eq!(fs::read_to_string(&file).unwrap(), text("top\n", &[10]));
    let mut copied = None;
    wait_until(&mut vcx, "the undone line", |vcx| {
        vcx.simulate_keystrokes("shift-down");
        vcx.simulate_keystrokes("secondary-c");
        vcx.simulate_keystrokes("left");
        copied = vcx.read_from_clipboard().and_then(|item| item.text());
        copied.as_deref() != Some("new 20\n")
    });
    assert_eq!(
        copied.as_deref(),
        Some("line 20\n"),
        "under the same cursor"
    );

    fs::write(repo.join("new.txt"), "new\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let new = ResourceRef {
        root_id: new_root,
        relative_path: "new.txt".into(),
    };
    state.update(&mut vcx, |s, cx| s.open_file_tab(new, cx));
    shown(&mut vcx, "change-mark-1", false);
    shown(&mut vcx, "change-mark-0", true);
    click(&mut vcx, "change-mark-0");
    shown(&mut vcx, "change-peek-0", true);
    click(&mut vcx, "Revert Change");
    assert!(vcx.debug_bounds("change-peek-undo").is_none());
}

#[gpui::test]
fn a_review_keeps_the_unsent_comments_of_each_chat(cx: &mut TestAppContext) {
    let files = ["a.txt", "b.txt"];
    let (_base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "review", &files.map(|file| (file, "one\n")));
    for file in files {
        fs::write(repo.join(file), "two\n").unwrap();
    }
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let chat = rt.create_chat(&pid).unwrap();
    let first = ResourceRef {
        root_id,
        relative_path: files[0].into(),
    };
    state.update(&mut vcx, |s, cx| {
        s.enter_editor_review_for_file_in_chat(Some(chat.clone()), None, first.clone(), cx);
    });
    let comment_box = |vcx: &mut VisualTestContext, open: bool| {
        wait_until(vcx, "the comment box", |vcx| {
            vcx.debug_bounds("diff-comment-submit").is_some() == open
        });
    };

    wait_until(&mut vcx, "the first file", |vcx| {
        vcx.debug_bounds("diff-cmt-0").is_some()
    });
    click(&mut vcx, "diff-cmt-0");
    comment_box(&mut vcx, true);
    vcx.simulate_input("half a thought");
    click(&mut vcx, "review-next-file");
    comment_box(&mut vcx, false);
    click(&mut vcx, "review-previous-file");
    comment_box(&mut vcx, true);
    click(&mut vcx, "diff-comment-submit");
    state.read_with(&vcx, |s, _| {
        let sent = &s.context_chips_for(&chat)[0].payload;
        assert!(sent.ends_with("half a thought"), "{sent}");
    });

    click(&mut vcx, "diff-cmt-0");
    comment_box(&mut vcx, true);
    vcx.simulate_input("for the first chat");
    let other_chat = rt.create_chat(&pid).unwrap();
    let review = |file: &ResourceRef, vcx: &mut VisualTestContext| {
        state.update(vcx, |s, cx| {
            let chat = Some(other_chat.clone());
            s.enter_editor_review_for_file_in_chat(chat, None, file.clone(), cx);
        });
        settle(vcx);
    };
    let second = ResourceRef {
        relative_path: files[1].into(),
        ..first.clone()
    };
    review(&second, &mut vcx);
    click(&mut vcx, "review-previous-file");
    wait_until(&mut vcx, "the first file again", |vcx| {
        vcx.debug_bounds("diff-cmt-0").is_some()
    });
    comment_box(&mut vcx, false);
    state.update(&mut vcx, |s, cx| {
        s.enter_editor_review_for_file_in_chat(Some(chat.clone()), None, first.clone(), cx);
    });
    comment_box(&mut vcx, true);
    click(&mut vcx, "diff-comment-submit");
    state.read_with(&vcx, |s, _| {
        let sent = &s.context_chips_for(&chat)[1].payload;
        assert!(sent.ends_with("for the first chat"), "{sent}");
    });
}

#[gpui::test]
fn an_unsent_comment_outlasts_other_projects_and_its_tab_asks_first(cx: &mut TestAppContext) {
    let (base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "comment", &[("a.txt", "one\n")]);
    fs::write(repo.join("a.txt"), "two\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let is_shown = |vcx: &mut VisualTestContext, part: &'static str| {
        wait_until(vcx, part, |vcx| vcx.debug_bounds(part).is_some());
    };
    let show_file = |project: &str, root_id: &str, vcx: &mut VisualTestContext| {
        let file = ResourceRef {
            root_id: root_id.to_owned(),
            relative_path: "a.txt".into(),
        };
        state.update(vcx, |s, cx| {
            s.create_chat_in_project(project, cx);
            s.window_mode = Editor;
            s.open_diff_tab(file, cx);
        });
        settle(vcx);
    };
    show_file(&pid, &root_id, &mut vcx);
    is_shown(&mut vcx, "diff-cmt-0");
    click(&mut vcx, "diff-cmt-0");
    is_shown(&mut vcx, "diff-comment-submit");
    vcx.simulate_input("half a thought");
    for name in ["b", "c", "d", "e", "f"] {
        fs::create_dir_all(base.join(name)).unwrap();
        let other = rt.create_project(&base.join(name)).unwrap().project;
        let other = other.unwrap();
        show_file(&other.id, &other.roots[0].id, &mut vcx);
    }
    show_file(&pid, &root_id, &mut vcx);
    is_shown(&mut vcx, "diff-comment-submit");

    vcx.dispatch_action(sage_gpui_shell::shell::CloseEditorTab);
    is_shown(&mut vcx, "editor-close-discard");
    click(&mut vcx, "editor-close-discard");
    wait_until(&mut vcx, "the tab to close", |vcx| {
        state.read_with(vcx, |s, _| s.editor_tabs.is_empty())
    });
}

#[gpui::test]
fn a_file_changed_on_disk_keeps_the_cursor_of_both_sides(cx: &mut TestAppContext) {
    let text = "one\ntwo\nthree\nfour\n";
    let (base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "cursors", &[("notes.txt", text)]);
    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    wait_until(&mut vcx, "notes loaded", |vcx| {
        read_active_editor_text(vcx) == text
    });
    state.update(&mut vcx, |s, cx| {
        s.run_side_command(SideCommand::SplitRight, cx);
    });
    settle(&mut vcx);
    let both_at = |vcx: &mut VisualTestContext, why: &str, places: [&'static str; 2]| {
        wait_until(vcx, why, |vcx| {
            places.iter().all(|place| vcx.debug_bounds(place).is_some())
        });
    };
    vcx.simulate_keystrokes("pageup down f6");
    settle(&mut vcx);
    vcx.simulate_keystrokes("pageup down down");
    both_at(
        &mut vcx,
        "a cursor on each side",
        ["code-tab-cursor-2-1", "code-tab-cursor-3-1"],
    );

    vcx.simulate_keystrokes("down shift-up");
    fs::write(repo.join("notes.txt"), format!("zero\n{text}")).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    both_at(
        &mut vcx,
        "both on their line",
        ["code-tab-cursor-3-1", "code-tab-cursor-4-1"],
    );
    vcx.simulate_keystrokes("secondary-c");
    let selected = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(selected.as_deref(), Some("three\n"));

    fs::write(repo.join("notes.txt"), text).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    both_at(
        &mut vcx,
        "both back on their line",
        ["code-tab-cursor-2-1", "code-tab-cursor-3-1"],
    );

    let changed = format!("zero\n{text}");
    fs::write(repo.join("notes.txt"), &changed).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    let press = |vcx: &mut VisualTestContext, keys: [&str; 2]| {
        for keys in keys {
            vcx.simulate_keystrokes(keys);
            vcx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
            });
            settle(vcx);
        }
        state.read_with(vcx, |s, _| s.active_editor_tab_id.clone())
    };
    let text_tab = press(&mut vcx, ["end", "home"]);
    let changes_tab = press(&mut vcx, ["secondary-shift-g", "end enter"]);
    assert_ne!(changes_tab, text_tab, "Enter opens the changes");
    let tab = press(&mut vcx, ["secondary-shift-e", "end enter"]);
    assert_eq!(tab, text_tab, "Enter opens the file");
    press(&mut vcx, ["secondary-shift-e", "escape"]);
    press(&mut vcx, ["secondary-a", "secondary-c"]);
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied,
        Some(changed.clone()),
        "Escape goes back to the text"
    );

    vcx.update(|window, _| window.activate_window());
    press(&mut vcx, ["secondary-shift-g", "end"]);
    fs::rename(repo.join(".git"), base.join("git")).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    settle(&mut vcx);
    vcx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    press(&mut vcx, ["secondary-a", "secondary-c"]);
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied,
        Some(changed),
        "without Git the text has the keyboard"
    );
    fs::rename(base.join("git"), repo.join(".git")).unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    click_discard_row(&mut vcx, &root_id, "notes.txt");
    wait_until(&mut vcx, "the file is discarded", |_| {
        fs::read_to_string(repo.join("notes.txt")).unwrap() == text
    });
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    settle(&mut vcx);
    vcx.simulate_input("message");
    press(&mut vcx, ["secondary-a", "secondary-c"]);
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("message"),
        "the keyboard stays there"
    );
}

#[gpui::test]
fn a_file_that_turns_binary_says_so_until_it_is_text_again(cx: &mut TestAppContext) {
    let (_base, repo, _, _, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "unreadable", &[("notes.txt", "one\n")]);
    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    focus_code_editor(&mut vcx);
    let write = |vcx: &mut VisualTestContext, bytes: &[u8]| {
        fs::write(repo.join("notes.txt"), bytes).unwrap();
        state.update(vcx, |s, cx| {
            s.git_revision = s.git_revision.wrapping_add(1);
            cx.notify();
        });
        let_disk_work_end(vcx);
    };
    let says_so = |vcx: &mut VisualTestContext| vcx.debug_bounds("code-save-as").is_some();
    write(&mut vcx, b"a\0b");
    assert!(says_so(&mut vcx), "with the text of the file");
    let file = fs::File::options().write(true).open(repo.join("notes.txt"));
    let file = file.unwrap();
    let as_before = file.metadata().unwrap().modified().unwrap();
    fs::write(repo.join("notes.txt"), "one").unwrap();
    file.set_modified(as_before).unwrap();
    let again = vcx.debug_bounds("code-read-again").expect("Try Again");
    vcx.simulate_click(again.center(), gpui::Modifiers::none());
    let_disk_work_end(&mut vcx);
    assert!(!says_so(&mut vcx), "readable again, with the same time");
    write(&mut vcx, b"one\n");

    vcx.simulate_keystrokes("secondary-home x");
    write(&mut vcx, b"a\0bc");
    assert!(says_so(&mut vcx), "with unsaved text");
    vcx.simulate_keystrokes("secondary-z");
    let_disk_work_end(&mut vcx);
    assert!(!tab_is_dirty(&state, &mut vcx, "notes.txt"));
    assert!(says_so(&mut vcx), "after undo");
    assert_eq!(read_active_editor_text(&mut vcx), "one\n");
    write(&mut vcx, b"two\n");
    assert!(!says_so(&mut vcx));
    assert_eq!(read_active_editor_text(&mut vcx), "two\n");
}

#[cfg(windows)]
fn hold_file(path: &Path, only_its_bytes: bool) -> impl FnOnce() + use<> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let mut options = fs::File::options();
    options.read(true);
    if !only_its_bytes {
        options.share_mode(0);
    }
    let held = options.open(path).unwrap();
    if only_its_bytes {
        held.lock().unwrap();
    }
    move || drop(held)
}

#[cfg(unix)]
fn hold_file(path: &Path, _: bool) -> impl FnOnce() + use<> {
    let (path, away) = (path.to_owned(), path.with_extension("held"));
    fs::rename(&path, &away).unwrap();
    let held = std::os::unix::net::UnixListener::bind(&path).unwrap();
    move || {
        drop(held);
        fs::rename(away, path).unwrap();
    }
}

#[gpui::test]
fn a_changed_file_that_is_held_says_so_and_is_read_when_free(cx: &mut TestAppContext) {
    let (_base, repo, _, _, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "held", &[("notes.txt", "start\n")]);
    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    focus_code_editor(&mut vcx);
    let look_again = |vcx: &mut VisualTestContext| {
        state.update(vcx, |s, cx| {
            s.git_revision = s.git_revision.wrapping_add(1);
            cx.notify();
        });
    };
    let is_shown = |vcx: &mut VisualTestContext, button| vcx.debug_bounds(button).is_some();
    let path = repo.join("notes.txt");
    let mut before = "start\n";
    for (only_its_bytes, was_binary, text) in [
        (false, false, "one\n"),
        (true, false, "two\n"),
        (false, true, "three\n"),
        (true, true, "four\n"),
    ] {
        if was_binary {
            fs::write(&path, b"a\0b").unwrap();
            look_again(&mut vcx);
            wait_until(&mut vcx, "binary", |vcx| is_shown(vcx, "code-save-as"));
        }
        fs::write(&path, text).unwrap();
        let let_go = hold_file(&path, only_its_bytes);
        look_again(&mut vcx);
        if was_binary {
            std::thread::sleep(Duration::from_secs(3));
            let_disk_work_end(&mut vcx);
        }
        wait_until(&mut vcx, "a notice", |vcx| is_shown(vcx, "code-read-again"));
        assert_eq!(read_active_editor_text(&mut vcx), before);
        let_go();
        if was_binary {
            click(&mut vcx, "code-read-again");
        } else {
            vcx.executor().advance_clock(Duration::from_secs(5));
        }
        wait_until(&mut vcx, "the new text", |vcx| {
            read_active_editor_text(vcx) == text
        });
        assert!(!is_shown(&mut vcx, "code-read-again"));
        before = text;
    }
}

#[gpui::test]
fn saving_cleans_up_only_when_asked_and_auto_save_never_overwrites(cx: &mut TestAppContext) {
    let (_base, repo, _, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "autosave", &[("notes.txt", "one  \ntwo  \nthree")]);
    let set = |vcx: &mut VisualTestContext, key: &str, value: serde_json::Value| {
        state.update(vcx, |s, cx| s.save_editor_setting(key, value, cx));
    };
    let on_disk = || fs::read_to_string(repo.join("notes.txt")).unwrap();
    let typed = |vcx: &mut VisualTestContext, text: &str| {
        vcx.simulate_input(text);
        settle(vcx);
        vcx.executor().advance_clock(Duration::from_secs(1));
        settle(vcx);
    };
    set(&mut vcx, "files.trimTrailingWhitespace", true.into());
    set(&mut vcx, "files.insertFinalNewline", true.into());
    let file = resource(&root_id, "notes.txt");
    state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("secondary-a pageup down end");
    typed(&mut vcx, "! ");
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    set(&mut vcx, "files.autoSave", "afterDelay".into());
    typed(&mut vcx, "");
    wait_until(&mut vcx, "saved as typed", |_| {
        on_disk() == "one  \ntwo  ! \nthree"
    });
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "cleaned up", |_| {
        on_disk() == "one\ntwo  !\nthree\n"
    });
    wait_until(&mut vcx, "the cursor on its line", |vcx| {
        vcx.debug_bounds("code-tab-cursor-2-7").is_some()
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "notes.txt"));

    vcx.simulate_input("a");
    let ask_to_quit = |vcx: &mut VisualTestContext, asks: bool| {
        state.update(vcx, |s, cx| {
            s.overlay = asks.then_some(ActiveOverlay::ConfirmQuit);
            cx.notify();
        });
        typed(vcx, "");
    };
    ask_to_quit(&mut vcx, true);
    assert_eq!(on_disk(), "one\ntwo  !\nthree\n", "the question waits");
    ask_to_quit(&mut vcx, false);
    wait_until(&mut vcx, "saved after Cancel", |_| {
        on_disk().contains("two  !a\n")
    });

    vcx.simulate_input("b");
    vcx.simulate_keystrokes("secondary-w");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("editor-close-question").is_some());
    state.update(&mut vcx, |s, cx| s.create_projectless_new_chat(cx));
    typed(&mut vcx, "");
    wait_until(&mut vcx, "saved after leaving the question", |_| {
        on_disk().contains("two  !ab\n")
    });
    state.update(&mut vcx, |s, cx| {
        s.open_project_folder(&pid, cx);
        s.set_window_mode(Editor, cx);
    });
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("secondary-a pageup down end");

    fs::write(repo.join("notes.txt"), "written elsewhere").unwrap();
    typed(&mut vcx, "?");
    wait_until(&mut vcx, "told about the conflict", |vcx| {
        vcx.debug_bounds("code-overwrite-disk").is_some()
    });
    typed(&mut vcx, "?");
    assert_eq!(on_disk(), "written elsewhere");
    assert!(read_active_editor_text(&mut vcx).contains("two  !ab??"));
}

#[gpui::test]
fn tab_indents_like_the_rest_of_the_file(cx: &mut TestAppContext) {
    let four = "def a():\n    if b:\n        c()\n    d()\n";
    let tabs = "all:\n\tone\n\ttwo\n";
    let two = "a:\n  b:\n    c: 1\n  d: 2\n";
    let files = [("four.py", four), ("Makefile", tabs), ("two.yml", two)];
    let (_base, repo, _, _, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "file-indent", &files);
    for ((name, before), indent) in files.into_iter().zip(["    ", "\t", "  "]) {
        let file = ResourceRef {
            root_id: root_id.clone(),
            relative_path: name.into(),
        };
        state.update(&mut vcx, |s, cx| s.open_file_tab(file, cx));
        focus_code_editor(&mut vcx);
        vcx.simulate_keystrokes("secondary-a pagedown tab x secondary-s");
        wait_until(&mut vcx, "saved with its own indent", |_| {
            fs::read_to_string(repo.join(name)).unwrap() == format!("{before}{indent}x")
        });
    }
}

#[gpui::test]
fn the_status_bar_changes_line_ending_indentation_encoding_and_language(cx: &mut TestAppContext) {
    let (_base, repo, _, project_id, root_id, state, mut vcx) = setup_repo_workbench(
        cx,
        "file-options",
        &[
            ("notes", "one\ntwo\n"),
            ("single", "a"),
            ("mixed", "one\r\ntwo\n"),
        ],
    );
    let pick = |vcx: &mut VisualTestContext, option: &'static str, typed: &str| {
        click(vcx, option);
        vcx.simulate_input(typed);
        vcx.simulate_keystrokes("enter");
        settle(vcx);
    };
    let on_disk = || fs::read_to_string(repo.join("notes")).unwrap();
    let file = |name: &str| ResourceRef {
        root_id: root_id.clone(),
        relative_path: name.into(),
    };
    let mixed = || fs::read_to_string(repo.join("mixed")).unwrap();
    state.update(&mut vcx, |s, cx| s.open_file_tab(file("mixed"), cx));
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("secondary-a pageup end x down y secondary-s");
    wait_until(&mut vcx, "saved with both line endings", |_| {
        mixed() == "onex\r\ntwoy\n"
    });
    pick(&mut vcx, "editor-status-eol", "lf");
    assert!(tab_is_dirty(&state, &mut vcx, "mixed"));
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "saved with one line ending", |_| {
        mixed() == "onex\ntwoy\n"
    });

    state.update(&mut vcx, |s, cx| s.open_file_tab(file("notes"), cx));
    focus_code_editor(&mut vcx);

    for (ending, is_dirty) in [("crlf", true), ("lf", false), ("crlf", true)] {
        pick(&mut vcx, "editor-status-eol", ending);
        assert_eq!(tab_is_dirty(&state, &mut vcx, "notes"), is_dirty);
    }
    assert_eq!(on_disk(), "one\ntwo\n");
    pick(&mut vcx, "editor-status-indent", "spaces: 4");
    pick(&mut vcx, "editor-status-language", "python");
    vcx.simulate_keystrokes("secondary-a pageup tab");
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "saved with the new line ending", |_| {
        on_disk() == "    one\r\ntwo\r\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "notes"));

    pick(&mut vcx, "editor-status-eol", "lf");
    fs::write(repo.join("notes"), "written elsewhere\n").unwrap();
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "told about the conflict", |vcx| {
        state.read_with(vcx, |s, _| {
            s.toasts.iter().any(|t| t.message.contains("conflict"))
        })
    });
    assert_eq!(on_disk(), "written elsewhere\n");

    state.update(&mut vcx, |s, cx| s.open_file_tab(file("single"), cx));
    settle(&mut vcx);
    focus_code_editor(&mut vcx);
    pick(&mut vcx, "editor-status-eol", "crlf");
    state.update(&mut vcx, |s, cx| {
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    settle(&mut vcx);
    vcx.simulate_input("b");
    vcx.simulate_keystrokes("enter secondary-s");
    wait_until(&mut vcx, "saved with the line ending chosen before", |_| {
        fs::read_to_string(repo.join("single"))
            .unwrap()
            .contains("\r\n")
    });

    vcx.simulate_input("é");
    pick(&mut vcx, "editor-status-encoding", "western");
    let western = fs::read(repo.join("single")).unwrap();
    assert!(western.contains(&0xe9) && !western.contains(&0xc3));
    let is_stored_unsaved = |vcx: &mut VisualTestContext| {
        let runtime = state.read_with(vcx, |s, _| s.runtime.clone());
        let opened = runtime.open_editor_document(&project_id, &file("single"));
        opened.unwrap().dirty
    };
    vcx.simulate_input("終");
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "refused but kept", is_stored_unsaved);
    vcx.simulate_input("x");
    vcx.simulate_keystrokes("left backspace secondary-s");
    wait_until(&mut vcx, "saved after a refusal", |_| {
        fs::read(repo.join("single")).unwrap().contains(&b'x')
    });
    vcx.simulate_input("終");
    vcx.simulate_keystrokes("secondary-s");
    wait_until(&mut vcx, "refused again", is_stored_unsaved);
    vcx.simulate_keystrokes("backspace");
    wait_until(&mut vcx, "forgotten once removed", |vcx| {
        !is_stored_unsaved(vcx)
    });
    vcx.simulate_input("終");
    pick(&mut vcx, "editor-status-encoding", "utf-16");
    assert!(
        fs::read(repo.join("single"))
            .unwrap()
            .starts_with(b"\xff\xfe")
    );
    pick(&mut vcx, "editor-status-encoding", "western");
    let is_told = state.read_with(&vcx, |s, _| {
        s.toasts.iter().any(|t| t.message.contains("終"))
    });
    assert!(is_told);

    vcx.simulate_input("終");
    vcx.simulate_keystrokes("secondary-s");
    pick(&mut vcx, "editor-status-encoding", "utf-8 with bom");
    wait_until(
        &mut vcx,
        "saved in the encoding chosen during a save",
        |_| {
            fs::read(repo.join("single"))
                .unwrap()
                .starts_with(b"\xef\xbb\xbf")
        },
    );
}

fn right_click(vcx: &mut VisualTestContext, selector: &'static str) {
    let target = vcx.debug_bounds(selector).expect(selector).center();
    vcx.simulate_mouse_down(target, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(target, MouseButton::Right, Modifiers::default());
    settle(vcx);
}

#[gpui::test]
fn a_worktree_is_created_opened_and_deleted_from_source_control(cx: &mut TestAppContext) {
    const ROW: &str = "scm-worktree-work";
    let files = [("a.txt", "one\n")];
    let (_base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(cx, "wt", &files);
    let vcx = &mut vcx;
    refresh_git_state(&rt, &pid, &state, vcx);
    click(vcx, "scm-part-Worktrees");
    wait_until(vcx, "the main folder", |vcx| {
        vcx.debug_bounds("scm-worktree-Main folder").is_some()
    });
    click(vcx, "scm-worktree-create");
    vcx.simulate_input("agent/work");
    vcx.update(|window, cx| window.focus_next(cx));
    vcx.simulate_keystrokes("secondary-a");
    let folder = repo.join("trees").join("work");
    vcx.simulate_input(folder.to_str().unwrap());
    vcx.simulate_keystrokes("enter");
    wait_until(vcx, "the new worktree", |vcx| {
        vcx.debug_bounds(ROW).is_some()
    });
    assert!(vcx.debug_bounds("scm-question-ok").is_none());

    let offers = |vcx: &mut VisualTestContext| {
        state.read_with(vcx, |s, _| {
            let mut messages = s.message_list.messages.iter();
            messages.any(|it| matches!(it.action, Some(MessageAction::OpenWorktree(..))))
        })
    };
    click(vcx, ROW);
    assert!(offers(vcx));
    let opened = state.read_with(vcx, |s, _| s.active_project.clone().unwrap());
    assert_ne!(opened.id, pid);
    refresh_git_state(&rt, &opened.id, &state, vcx);
    wait_until(vcx, "the way back", |vcx| {
        vcx.debug_bounds("scm-worktree-Main folder").is_some()
    });
    click(vcx, "scm-worktree-Main folder");
    state.read_with(vcx, |s, _| {
        assert_eq!(s.active_project.as_ref().unwrap().id, pid);
    });
    refresh_git_state(&rt, &pid, &state, vcx);

    let ask = |vcx: &mut VisualTestContext| {
        wait_until(vcx, "the worktree row", |vcx| {
            vcx.debug_bounds(ROW).is_some()
        });
        right_click(vcx, ROW);
        click(vcx, "worktree-ctx-delete");
    };
    let refused = |vcx: &mut VisualTestContext, why: &str| {
        wait_until(vcx, why, |vcx| {
            state.read_with(vcx, |s, _| {
                s.toasts
                    .last()
                    .is_some_and(|toast| toast.message.contains(why))
            })
        });
        assert!(folder.exists());
    };
    let chat = rt.create_chat(&opened.id).unwrap();
    let session =
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
        capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at,
        terminal_at) VALUES('s',?1,?2,1,'claude-acp',?3,'{}','failed','cold',0,1,1,1000,2000,2000)";
    let digest = "0".repeat(64);
    let connection = rt.engine().database().write_connection().unwrap();
    connection
        .execute(session, [&opened.id, &chat, &digest])
        .unwrap();
    drop(connection);
    ask(vcx);
    refused(vcx, "The chat “New chat” works in it. Mark it as done");
    assert!(vcx.debug_bounds("scm-question-ok").is_none());
    state.update(vcx, |s, cx| s.set_done(&chat, true, cx));

    let nested = resource(&root_id, "trees/work/a.txt");
    state.update(vcx, |s, cx| s.open_file_tab(nested, cx));
    ask(vcx);
    refused(vcx, "a.txt” is open");
    state.update(vcx, |s, cx| {
        let tab = s.active_editor_tab_id.clone().unwrap();
        s.close_editor_tab(&tab, cx);
    });

    fs::write(folder.join("new.txt"), "mine\n").unwrap();
    ask(vcx);
    wait_until(vcx, "the question", |vcx| {
        vcx.debug_bounds("scm-question-ok").is_some()
    });
    click(vcx, "scm-question-ok");
    refused(vcx, "not committed");
    fs::remove_file(folder.join("new.txt")).unwrap();
    click(vcx, "scm-question-ok");
    wait_until(vcx, "the worktree is gone", |vcx| {
        vcx.debug_bounds(ROW).is_none() && !folder.exists()
    });
    git(&repo, &["rev-parse", "--verify", "agent/work"]);
    assert!(!offers(vcx), "nothing is left to open");
    state.update(vcx, |s, cx| s.open_surface_page(SurfacePage::Projects, cx));
    settle(vcx);
    let mut lists = |id: &str| {
        let row: &'static str = format!("surface-row-{id}").leak();
        vcx.debug_bounds(row).is_some()
    };
    assert!(lists(&pid) && !lists(&opened.id));
    let mut shows_after_restart = || {
        let restarted = vcx.new(|_| WorkbenchState::new(rt.clone()));
        restarted.update(vcx, |s, cx| s.open_surface_page(SurfacePage::Projects, cx));
        let page = vcx.update(|window, cx| {
            window.replace_root(cx, |window, cx| {
                WorkbenchView::new(restarted.clone(), window, cx)
            })
        });
        settle(vcx);
        drop(page);
        let row: &'static str = format!("surface-row-{}", opened.id).leak();
        vcx.debug_bounds(row).is_some()
    };
    assert!(!shows_after_restart());
    git(
        &repo,
        &["worktree", "add", folder.to_str().unwrap(), "agent/work"],
    );
    assert!(shows_after_restart(), "it was made again");
    let connection = rt.engine().database().write_connection().unwrap();
    let count = "SELECT count(*) FROM chats WHERE id=?1";
    let kept: i64 = connection
        .query_row(count, [&chat], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1, "its chat stays");
    drop(connection);
    drop(rt);
}

#[gpui::test]
fn the_changes_of_an_old_commit_offer_no_stage_or_discard(cx: &mut TestAppContext) {
    let files = [("keep.txt", "one\n")];
    let (_base, repo, rt, pid, _, state, mut vcx) = setup_repo_workbench(cx, "graph", &files);
    let row = |repo: &Path| -> &'static str {
        let out = Command::new("git")
            .current_dir(repo)
            .args(["rev-parse", "HEAD"])
            .output();
        let oid = String::from_utf8(out.unwrap().stdout).unwrap();
        format!("graph-commit-{}", oid.trim()).leak()
    };
    fs::write(repo.join("keep.txt"), "two\n").unwrap();
    git(&repo, &["commit", "-am", "second"]);
    let second = row(&repo);
    fs::write(repo.join("keep.txt"), "unsaved work\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    wait_until(&mut vcx, "the commit is listed", |vcx| {
        vcx.debug_bounds(second).is_some()
    });
    click(&mut vcx, second);
    let file = "graph-file-keep.txt";
    wait_until(&mut vcx, "its file is listed", |vcx| {
        vcx.debug_bounds(file).is_some()
    });
    click(&mut vcx, file);
    assert!(vcx.debug_bounds("diff-next-change").is_some());
    assert!(vcx.debug_bounds("diff-stage").is_none());
    assert!(vcx.debug_bounds("diff-discard").is_none());
}
