//! PR08-O2 black-box contracts for Editor Git Discard clean-file reload and dirty-edit preservation.
//!
//! Contracts locked in:
//! 1. Clicking Source Control Discard reloads a clean open Editor File tab (active or inactive)
//!    with reverted on-disk content and refreshed base version so subsequent edit + Save succeeds.
//! 2. Clicking Source Control Discard preserves unsaved edits and `dirty = true` on a dirty open
//!    Editor File tab, and a subsequent Save triggers save-conflict protection instead of clobbering disk.
//! 3. Discarding an unrelated file leaves another clean open File tab's content and clean state intact.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use sage_domain::chat::WorkbenchWindowMode::Editor;
use sage_domain::resource::ResourceRef;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{EditorRailTab, EditorTabKind, WorkbenchState};
use uuid::Uuid;

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
}

fn wait_until(
    vcx: &mut VisualTestContext,
    why: &str,
    mut cond: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond(vcx) {
        assert!(Instant::now() < deadline, "timed out waiting for: {why}");
        settle(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(vcx);
}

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
    PathBuf,
    PathBuf,
    BackendRuntime,
    String,
    String,
    gpui::Entity<WorkbenchState>,
    VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-pr08-o2-{tag}-{}", Uuid::new_v4()));
    let repo = base.join("repo");
    fs::create_dir_all(&repo).expect("create repo dir");
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage Discard Test"]);
    git(&repo, &["config", "user.email", "discard@sage.local"]);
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
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.active_project = Some(proj);
        s.window_mode = Editor;
        s.sidebar_collapsed = false;
        s.editor_rail_tab = EditorRailTab::Git;
        s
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
    let status = rt.git_status(pid).expect("git status");
    state.update(vcx, |s, cx| {
        s.repositories = status;
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    settle(vcx);
}

fn focus_code_editor(vcx: &mut VisualTestContext) {
    let pt = gpui::point(gpui::px(760.0), gpui::px(260.0));
    vcx.simulate_click(pt, Modifiers::default());
    settle(vcx);
}

fn read_active_editor_text(vcx: &mut VisualTestContext) -> String {
    focus_code_editor(vcx);
    #[cfg(target_os = "macos")]
    let (all, copy) = ("cmd-a", "cmd-c");
    #[cfg(not(target_os = "macos"))]
    let (all, copy) = ("ctrl-a", "ctrl-c");
    vcx.simulate_keystrokes(all);
    vcx.simulate_keystrokes(copy);
    settle(vcx);
    vcx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

fn click_discard_row(vcx: &mut VisualTestContext, disc_id: &'static str, ok_id: &'static str) {
    wait_until(vcx, "discard icon button visible", |vcx| {
        vcx.debug_bounds(disc_id).is_some()
    });
    let disc = vcx.debug_bounds(disc_id).expect("discard icon bounds");
    vcx.simulate_click(disc.center(), Modifiers::default());
    wait_until(vcx, "discard confirm button visible", |vcx| {
        vcx.debug_bounds(ok_id).is_some()
    });
    let ok = vcx.debug_bounds(ok_id).expect("confirm button bounds");
    vcx.simulate_click(ok.center(), Modifiers::default());
    settle(vcx);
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
fn git_discard_reloads_clean_active_and_inactive_tabs_and_keeps_unrelated_clean(
    cx: &mut TestAppContext,
) {
    let (base, repo, rt, pid, root_id, state, mut vcx) = setup_repo_workbench(
        cx,
        "clean-reload",
        &[
            ("alpha.txt", "alpha committed\n"),
            ("beta.txt", "beta committed\n"),
            ("keep.txt", "keep committed\n"),
        ],
    );
    fs::write(repo.join("alpha.txt"), "alpha modified on disk\n").unwrap();
    fs::write(repo.join("beta.txt"), "beta modified on disk\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    let alpha = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "alpha.txt".into(),
    };
    let beta = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "beta.txt".into(),
    };
    let keep = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "keep.txt".into(),
    };

    // Open beta and keep first so beta becomes an inactive background tab when alpha is active.
    state.update(&mut vcx, |s, cx| {
        s.open_file_tab(keep.clone(), cx);
        s.open_file_tab(beta.clone(), cx);
        s.open_file_tab(alpha.clone(), cx);
    });
    wait_until(&mut vcx, "alpha initial content loaded", |vcx| {
        read_active_editor_text(vcx) == "alpha modified on disk\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "alpha.txt"));

    // Click Source Control Discard on alpha.txt (row 0 in unstaged alphabetical order).
    let prev_rev = state.read_with(&vcx, |s, _| s.git_revision);
    click_discard_row(&mut vcx, "scm-0-unstaged-0-disc", "scm-0-unstaged-0-ok");
    wait_until(&mut vcx, "git revision advanced after discard", |vcx| {
        state.read_with(vcx, |s, _| s.git_revision != prev_rev)
    });
    assert_eq!(
        fs::read_to_string(repo.join("alpha.txt")).unwrap(),
        "alpha committed\n"
    );

    // Contract 1a: active clean tab must immediately reload reverted on-disk content.
    wait_until(&mut vcx, "active clean tab reloads reverted text", |vcx| {
        read_active_editor_text(vcx) == "alpha committed\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "alpha.txt"));

    // Subsequent edit + Save on the reloaded clean tab must succeed with no save-conflict toast.
    focus_code_editor(&mut vcx);
    #[cfg(target_os = "macos")]
    let save_chord = "cmd-s";
    #[cfg(not(target_os = "macos"))]
    let save_chord = "ctrl-s";
    vcx.simulate_keystrokes("end ! ");
    settle(&mut vcx);
    assert!(tab_is_dirty(&state, &mut vcx, "alpha.txt"));
    let prev_save_rev = state.read_with(&vcx, |s, _| s.editor_save_revision);
    vcx.simulate_keystrokes(save_chord);
    wait_until(&mut vcx, "save succeeds after discard reload", |vcx| {
        state.read_with(vcx, |s, _| s.editor_save_revision != prev_save_rev)
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "alpha.txt"));
    assert!(
        !state.read_with(&vcx, |s, _| s.toasts.iter().any(|t| t.is_error)),
        "reloaded clean tab must save without conflict error"
    );

    // Contract 1b: discard beta.txt while it is an inactive clean background tab, then switch to it.
    refresh_git_state(&rt, &pid, &state, &mut vcx);
    // alpha.txt (row 0) and beta.txt (row 1) are now unstaged; discard beta.txt (row 1).
    let prev_rev = state.read_with(&vcx, |s, _| s.git_revision);
    click_discard_row(&mut vcx, "scm-0-unstaged-1-disc", "scm-0-unstaged-1-ok");
    wait_until(
        &mut vcx,
        "git revision advanced after beta discard",
        |vcx| state.read_with(vcx, |s, _| s.git_revision != prev_rev),
    );
    assert_eq!(
        fs::read_to_string(repo.join("beta.txt")).unwrap(),
        "beta committed\n"
    );
    state.update(&mut vcx, |s, cx| s.open_file_tab(beta.clone(), cx));
    wait_until(&mut vcx, "inactive clean tab reloads on switch", |vcx| {
        read_active_editor_text(vcx) == "beta committed\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "beta.txt"));

    // Contract 3: unrelated clean tab `keep.txt` remains intact and clean.
    state.update(&mut vcx, |s, cx| s.open_file_tab(keep.clone(), cx));
    wait_until(&mut vcx, "unrelated clean tab intact", |vcx| {
        read_active_editor_text(vcx) == "keep committed\n"
    });
    assert!(!tab_is_dirty(&state, &mut vcx, "keep.txt"));

    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn git_discard_preserves_dirty_buffer_and_retains_save_conflict_guard(cx: &mut TestAppContext) {
    let (base, repo, rt, pid, root_id, state, mut vcx) =
        setup_repo_workbench(cx, "dirty-preserve", &[("notes.txt", "committed line\n")]);
    fs::write(repo.join("notes.txt"), "disk modified line\n").unwrap();
    refresh_git_state(&rt, &pid, &state, &mut vcx);

    let notes = ResourceRef {
        root_id,
        relative_path: "notes.txt".into(),
    };
    state.update(&mut vcx, |s, cx| s.open_file_tab(notes.clone(), cx));
    wait_until(&mut vcx, "notes initial disk edit loaded", |vcx| {
        read_active_editor_text(vcx) == "disk modified line\n"
    });

    // Make unsaved in-memory edits so the open tab is dirty.
    focus_code_editor(&mut vcx);
    vcx.simulate_keystrokes("home U N S A V E D _ ");
    settle(&mut vcx);
    let dirty_text = read_active_editor_text(&mut vcx);
    assert!(
        dirty_text.contains("UNSAVED_"),
        "expected unsaved edit in editor, got: {dirty_text:?}"
    );
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    // Click Source Control Discard on notes.txt.
    let prev_rev = state.read_with(&vcx, |s, _| s.git_revision);
    click_discard_row(&mut vcx, "scm-0-unstaged-0-disc", "scm-0-unstaged-0-ok");
    wait_until(
        &mut vcx,
        "git revision advanced after dirty discard",
        |vcx| state.read_with(vcx, |s, _| s.git_revision != prev_rev),
    );
    assert_eq!(
        fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "committed line\n"
    );

    // Allow any background sync task to finish, then confirm unsaved edits survived untouched.
    for _ in 0..8 {
        settle(&mut vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read_active_editor_text(&mut vcx), dirty_text);
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    // Pressing Save must hit the conflict guard instead of silently overwriting the reverted file.
    state.update(&mut vcx, |s, _| s.toasts.clear());
    focus_code_editor(&mut vcx);
    #[cfg(target_os = "macos")]
    let save_chord = "cmd-s";
    #[cfg(not(target_os = "macos"))]
    let save_chord = "ctrl-s";
    vcx.simulate_keystrokes(save_chord);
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
    assert_eq!(
        fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "committed line\n",
        "conflict guard must prevent silently clobbering reverted disk file"
    );
    assert!(tab_is_dirty(&state, &mut vcx, "notes.txt"));

    let _ = fs::remove_dir_all(&base);
}
