use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AppContext as _, Entity, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, TestAppContext, VisualTestContext, point, px, size,
};
use sage_domain::chat::WorkbenchWindowMode::{Editor, Surface};
use sage_domain::editor::BufferSnapshotRequest;
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{
    ActiveOverlay, EditorRailTab, MessageAction, SurfacePage, UnsavedFiles, WorkbenchState,
};
use sage_gpui_shell::shell::close_guard::{confirm_quit_text_with_terminals, handle_explicit_quit};
use sage_gpui_shell::shell::{ShowWelcome, WorkbenchView};
use sage_repo_state::RefreshReason;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    EditorBufferStore as _, EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs,
};

use crate::editor_steps::{click, settle, wait_until};

struct Folder {
    path: PathBuf,
    project_id: String,
    root_id: String,
}

impl Folder {
    fn file(&self, path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: path.into(),
        }
    }
}

fn add_folder(rt: &BackendRuntime, base: &Path, name: &str) -> Folder {
    let path = base.join(name);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("one.txt"), "one\n").unwrap();
    fs::write(path.join("two.txt"), "two\n").unwrap();
    fs::write(path.join("long.txt"), "line\n".repeat(400)).unwrap();
    let project = rt.create_project(&path).unwrap().project.unwrap();
    Folder {
        path,
        project_id: project.id.clone(),
        root_id: project.roots[0].id.clone(),
    }
}

fn open_window(
    rt: &BackendRuntime,
    cx: &mut TestAppContext,
) -> (Entity<WorkbenchState>, VisualTestContext) {
    let state = cx.new(|_| {
        let mut state = WorkbenchState::new(rt.clone());
        state.window_mode = Editor;
        state.overlay = None;
        state.show_startup_editor();
        state
    });
    let shown = state.clone();
    let window = cx.add_window(move |window, cx| WorkbenchView::new(shown, window, cx));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(&mut vcx);
    (state, vcx)
}

fn two_folders(
    cx: &mut TestAppContext,
) -> (
    TestTempDir,
    BackendRuntime,
    Folder,
    Folder,
    Entity<WorkbenchState>,
    VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-folder-tabs");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let no_welcome = ("workbench.startupEditor".to_owned(), "none".into());
    rt.settings()
        .set_editor_settings(&BTreeMap::from([no_welcome]))
        .unwrap();
    let web = add_folder(&rt, &base, "web");
    let api = add_folder(&rt, &base, "api");
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    (base, rt, api, web, state, vcx)
}

fn switch(state: &Entity<WorkbenchState>, folder: &Folder, vcx: &mut VisualTestContext) {
    state.update(vcx, |state, cx| {
        state.create_chat_in_project(&folder.project_id, cx);
        state.window_mode = Editor;
        cx.notify();
    });
    settle(vcx);
}

fn open(state: &Entity<WorkbenchState>, file: ResourceRef, vcx: &mut VisualTestContext) {
    state.update(vcx, |state, cx| state.open_file_tab(file, cx));
    wait_until(vcx, "the editor body", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
}

fn type_text(keys: &str, vcx: &mut VisualTestContext) {
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle(vcx);
    vcx.simulate_keystrokes(keys);
    settle(vcx);
}

fn ask_to_quit(state: &Entity<WorkbenchState>, vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| handle_explicit_quit(state, window, cx));
    settle(vcx);
}

fn press(key: &str, vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes(&format!("secondary-{key}"));
    settle(vcx);
}

fn sides(state: &Entity<WorkbenchState>, vcx: &VisualTestContext) -> Vec<(Vec<String>, bool)> {
    state.read_with(vcx, |state, _| {
        let sides = state.shown_editor_sides().into_iter();
        sides
            .map(|side| {
                let titles = side.tabs.into_iter().map(|tab| tab.title);
                (titles.collect(), side.is_active)
            })
            .collect()
    })
}

fn side(titles: &[&str], is_active: bool) -> (Vec<String>, bool) {
    (tabs(titles, "").0, is_active)
}

fn shown(state: &Entity<WorkbenchState>, vcx: &VisualTestContext) -> (Vec<String>, String) {
    state.read_with(vcx, |state, _| {
        let title = |id: &str| {
            state
                .editor_tabs
                .iter()
                .find(|tab| tab.id == id)
                .map(|tab| tab.title.clone())
                .unwrap_or_default()
        };
        (
            state.editor_tabs.iter().map(|t| t.title.clone()).collect(),
            state
                .active_editor_tab_id
                .as_deref()
                .map(title)
                .unwrap_or_default(),
        )
    })
}

fn tabs(titles: &[&str], active: &str) -> (Vec<String>, String) {
    (
        titles.iter().map(|t| (*t).to_owned()).collect(),
        active.to_owned(),
    )
}

#[gpui::test]
fn each_folder_shows_its_own_tabs_also_after_a_restart(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("two.txt"), &mut vcx);
    open(&state, api.file("one.txt"), &mut vcx);
    let first = state.read_with(&vcx, |s, _| s.editor_tabs[0].id.clone());
    state.update(&mut vcx, |s, cx| s.select_editor_tab(first, cx));

    switch(&state, &web, &mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&[], ""));
    open(&state, web.file("one.txt"), &mut vcx);

    switch(&state, &api, &mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["two.txt", "one.txt"], "two.txt")
    );
    switch(&state, &web, &mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&["one.txt"], "one.txt"));

    state.update(&mut vcx, |s, cx| {
        s.create_private_chat(cx);
    });
    settle(&mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&[], ""));

    state.update(&mut vcx, |s, _| s.flush_editor_tabs());
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["two.txt", "one.txt"], "two.txt")
    );
    switch(&state, &web, &mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&["one.txt"], "one.txt"));
}

#[gpui::test]
fn a_typed_commit_message_waits_in_its_folder_also_after_a_restart(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    let mut git = std::process::Command::new("git");
    let init = git.args(["init", "-q"]).current_dir(&api.path).status();
    assert!(init.unwrap().success());
    let show = |state: &Entity<WorkbenchState>, vcx: &mut VisualTestContext| {
        switch(state, &api, vcx);
        let read = rt.engine().repo_state();
        let read = read.refresh_and_wait(&api.project_id, RefreshReason::UserRefresh);
        let _ = rt.tokio_handle().block_on(read);
        state.update(vcx, |s, cx| {
            let project_id = Some(api.project_id.clone());
            s.handle_backend_event(BackendEvent::RepoStateChanged { project_id }, cx);
            s.sidebar_collapsed = false;
            s.editor_rail_tab = EditorRailTab::Git;
        });
        settle(vcx);
        click(vcx, "scm-message");
        press("a", vcx);
        press("x", vcx);
        vcx.read_from_clipboard().and_then(|item| item.text())
    };
    assert_eq!(show(&state, &mut vcx), None);
    vcx.simulate_input("Half a message");
    switch(&state, &web, &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    let (reopened, mut reopened_vcx) = open_window(&rt, cx);
    let typed = Some("Half a message".to_owned());
    assert_eq!(show(&reopened, &mut reopened_vcx), typed);
    assert_eq!(show(&state, &mut vcx), typed);
}

#[gpui::test]
fn unsaved_text_waits_in_its_folder_and_quitting_asks_about_it(cx: &mut TestAppContext) {
    let (_base, _rt, api, web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("home x", &mut vcx);
    let unsaved = |state: &Entity<WorkbenchState>, vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| {
            (s.unsaved_files(), s.unsaved_files_in_other_folders())
        })
    };
    let one = UnsavedFiles {
        count: 1,
        folders: vec!["api".into()],
    };
    let none = UnsavedFiles::default();
    assert_eq!(unsaved(&state, &vcx), (one.clone(), none.clone()));
    assert!(vcx.debug_bounds("editor-unsaved-elsewhere").is_none());

    switch(&state, &web, &mut vcx);
    assert_eq!(unsaved(&state, &vcx), (one.clone(), one.clone()));
    ask_to_quit(&state, &mut vcx);
    state.update(&mut vcx, |s, cx| {
        assert_eq!(s.overlay, Some(ActiveOverlay::ConfirmQuit));
        let (title, detail) =
            confirm_quit_text_with_terminals(0, 0, false, &s.unsaved_files(), false);
        assert_eq!(title, "1 file is not saved");
        assert!(detail.contains("in api"), "{detail}");
        s.overlay = None;
        cx.notify();
    });
    settle(&mut vcx);
    click(&mut vcx, "editor-unsaved-elsewhere");
    assert_eq!(shown(&state, &vcx), tabs(&["one.txt"], "one.txt"));
    assert_eq!(unsaved(&state, &vcx), (one, none.clone()));

    type_text("end", &mut vcx);
    press("s", &mut vcx);
    wait_until(&mut vcx, "the file to be saved", |vcx| {
        unsaved(&state, vcx).0 == none
    });
    assert!(
        fs::read_to_string(api.path.join("one.txt"))
            .unwrap()
            .contains('x')
    );
}

#[gpui::test]
fn waiting_unsaved_text_of_the_other_side_is_found_and_names_its_folder(cx: &mut TestAppContext) {
    let (base, rt, api, web, state, mut vcx) = two_folders(cx);
    for name in ["one.txt", "two.txt"] {
        open(&state, api.file(name), &mut vcx);
    }
    type_text("x", &mut vcx);
    press("alt-right", &mut vcx);
    vcx.simulate_keystrokes("f6");
    switch(&state, &web, &mut vcx);
    click(&mut vcx, "editor-unsaved-elsewhere");
    let found = [side(&["one.txt"], false), side(&["two.txt"], true)];
    assert_eq!(sides(&state, &vcx), found);

    let more = base.join("more");
    fs::create_dir(&more).unwrap();
    rt.add_project_root(&api.project_id, &more).unwrap();
    switch(&state, &web, &mut vcx);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    let named = [side(&["api/one.txt"], false), side(&["api/two.txt"], true)];
    assert_eq!(sides(&state, &vcx), named);
}

#[gpui::test]
fn stored_tabs_come_back_without_files_of_other_folders(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    let side = |files: &[ResourceRef], active| SavedEditorSide {
        tabs: files
            .iter()
            .map(|resource| SavedEditorTab::File {
                resource: resource.clone(),
                place: EditorPlace::default(),
            })
            .collect(),
        active: Some(active),
    };
    let mut other_side = side(&[web.file("long.txt")], 0);
    let commit = serde_json::json!("0123456789012345678901234567890123456789");
    let pull_request = serde_json::json!({
        "number": 7,
        "base": "refs/remotes/origin/main",
        "head": "refs/heads/web",
    });
    for committed in [commit, pull_request] {
        let resource = web.file("one.txt");
        let tab = serde_json::json!({"kind": "diff", "resource": resource, "commit": committed});
        other_side.tabs.push(serde_json::from_value(tab).unwrap());
    }
    let saved = SavedEditorTabs {
        active_side: side(
            &[
                web.file("two.txt"),
                api.file("one.txt"),
                web.file("one.txt"),
            ],
            2,
        ),
        other_side: Some(other_side),
        right_is_active: true,
    };
    rt.settings()
        .set_editor_open_tabs(&web.project_id, &saved)
        .unwrap();
    switch(&state, &web, &mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["two.txt", "one.txt"], "one.txt")
    );

    state.update(&mut vcx, |s, cx| {
        s.close_resource_tabs(&web.project_id, &web.file("two.txt"), cx);
        s.open_welcome(cx);
        s.flush_editor_tabs();
    });
    let stored = rt.settings().editor_open_tabs(&web.project_id).unwrap();
    let left = SavedEditorTabs {
        active_side: SavedEditorSide {
            active: None,
            ..side(&[web.file("one.txt")], 0)
        },
        ..saved
    };
    assert_eq!(stored, Some(left));
}

#[gpui::test]
fn a_save_that_ends_during_the_quit_question_goes_on_with_quitting(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("x", &mut vcx);
    let overlay = |vcx: &VisualTestContext| state.read_with(vcx, |s, _| s.overlay);
    ask_to_quit(&state, &mut vcx);
    assert_eq!(overlay(&vcx), Some(ActiveOverlay::ConfirmQuit));
    state.update(&mut vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    settle(&mut vcx);
    press("s", &mut vcx);
    ask_to_quit(&state, &mut vcx);
    wait_until(&mut vcx, "the question to go away", |vcx| {
        overlay(vcx).is_none()
    });
    let saved = fs::read_to_string(api.path.join("one.txt")).unwrap();
    assert!(saved.contains('x'));
}

fn remove_project(state: &Entity<WorkbenchState>, folder: &Folder, vcx: &mut VisualTestContext) {
    state.update(vcx, |s, cx| {
        s.set_window_mode(Surface, cx);
        s.open_surface_page(SurfacePage::Projects, cx);
    });
    settle(vcx);
    let more = format!("surface-more-{}", folder.project_id).leak();
    for target in [&*more, "pa-rm", "proj-rm-ok"] {
        click(vcx, target);
    }
}

#[gpui::test]
fn a_deleted_folder_leaves_open_recent_and_a_restored_one_returns(cx: &mut TestAppContext) {
    let (base, _rt, _api, web, state, mut vcx) = two_folders(cx);
    state.update(&mut vcx, |state, cx| state.open_welcome(cx));
    let row: &'static str = format!("welcome-recent-{}", web.project_id).leak();
    let is_listed = |vcx: &mut VisualTestContext| vcx.debug_bounds(row).is_some();
    wait_until(&mut vcx, "the folder is listed", is_listed);

    let elsewhere = base.join("elsewhere");
    fs::rename(&web.path, &elsewhere).unwrap();
    vcx.update(|_, cx| sage_gpui_shell::shell::handle_window_focus(&state, cx));
    wait_until(&mut vcx, "the folder left the list", |vcx| !is_listed(vcx));

    fs::rename(&elsewhere, &web.path).unwrap();
    vcx.update(|_, cx| sage_gpui_shell::shell::handle_window_focus(&state, cx));
    wait_until(&mut vcx, "the folder is listed again", is_listed);
}

fn rename_two_to_one(vcx: &mut VisualTestContext) {
    click(vcx, "explorer-entry-two.txt");
    vcx.simulate_keystrokes("up down f2");
    settle(vcx);
    press("a", vcx);
    vcx.simulate_input("one.txt");
    vcx.simulate_keystrokes("enter");
}

fn copied_text(vcx: &mut VisualTestContext) -> String {
    click(vcx, "code-tab-editor-body");
    press("a", vcx);
    press("c", vcx);
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    copied.unwrap_or_default()
}

#[gpui::test]
fn text_of_a_failed_save_is_unsaved_after_a_restart_and_keeps_its_project(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    let on_disk = |name| {
        rt.open_editor_document(&api.project_id, &api.file(name))
            .unwrap()
    };
    let left_by_failed_save = BufferSnapshotRequest {
        resource: api.file("one.txt"),
        base: on_disk("one.txt").base,
        line_ending: "lf".into(),
        encoding: Default::default(),
        content: "two\n".into(),
        revision: 1,
    };
    rt.engine()
        .database()
        .persist_editor_buffer(
            &api.project_id,
            &left_by_failed_save,
            "two\n",
            &on_disk("two.txt").base.fingerprint,
        )
        .unwrap();
    let stored = || {
        rt.engine()
            .database()
            .unsaved_editor_files(&api.project_id)
            .unwrap()
    };
    open(&state, api.file("one.txt"), &mut vcx);
    open(&state, api.file("two.txt"), &mut vcx);
    switch(&state, &web, &mut vcx);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());

    let (state, mut vcx) = open_window(&rt, cx);
    let elsewhere = |s: &WorkbenchState| s.unsaved_files_in_other_folders().count;
    assert_eq!(state.read_with(&vcx, |s, _| elsewhere(s)), 1);
    remove_project(&state, &api, &mut vcx);
    let is_listed = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| {
            s.projects.iter().any(|p| p.id == api.project_id)
        })
    };
    assert!(is_listed(&vcx));
    assert_eq!(stored(), [api.file("one.txt")]);

    fs::write(api.path.join("two.txt"), "other").unwrap();
    switch(&state, &api, &mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["one.txt", "two.txt"], "two.txt")
    );
    assert_eq!(state.read_with(&vcx, |s, _| s.unsaved_files().count), 1);

    fs::remove_file(api.path.join("one.txt")).unwrap();
    rename_two_to_one(&mut vcx);
    wait_until(&mut vcx, "the new name", |_| {
        !api.path.join("two.txt").exists()
    });
    click(&mut vcx, "editor-tab-left-0");
    assert_eq!(copied_text(&mut vcx), "two\n");

    wait_until(&mut vcx, "the folder to be free", |_| {
        fs::remove_dir_all(&api.path).is_ok()
    });
    let tab = vcx.debug_bounds("editor-tab-left-0").unwrap();
    vcx.simulate_mouse_move(tab.center(), None, Modifiers::default());
    settle(&mut vcx);
    let close = point(tab.right() - px(16.0), tab.center().y);
    vcx.simulate_click(close, Modifiers::default());
    settle(&mut vcx);
    click(&mut vcx, "editor-close-discard");
    wait_until(&mut vcx, "the text to be discarded", |_| {
        stored().is_empty()
    });
    remove_project(&state, &api, &mut vcx);
    assert!(!is_listed(&vcx));
}

#[gpui::test]
fn the_keyboard_is_back_in_the_file_after_other_levels_menus_and_panels(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    vcx.update(|window, _| window.activate_window());
    type_text("secondary-home a", &mut vcx);
    let on_disk = || fs::read_to_string(api.path.join("one.txt")).unwrap();
    let mut typed = String::from("a");
    let mut types_on = |why: &str, key: &str, vcx: &mut VisualTestContext| {
        settle(vcx);
        vcx.simulate_keystrokes(key);
        press("s", vcx);
        typed.push_str(key);
        wait_until(vcx, why, |_| on_disk() == format!("{typed}one\n"));
    };
    for (level, key) in [("1", "b"), ("2", "c")] {
        press(level, &mut vcx);
        press("3", &mut vcx);
        types_on(level, key, &mut vcx);
    }
    press("p", &mut vcx);
    vcx.simulate_keystrokes("escape");
    types_on("search", "d", &mut vcx);
    vcx.simulate_keystrokes("f10 escape");
    types_on("menus", "e", &mut vcx);
    press("j", &mut vcx);
    click(&mut vcx, "term-close-dock");
    types_on("the X of the panel", "f", &mut vcx);
    click(&mut vcx, "explorer-entry-one.txt");
    press("b", &mut vcx);
    types_on("the side bar", "g", &mut vcx);
    press("b", &mut vcx);

    click(&mut vcx, "explorer-entry-two.txt");
    vcx.simulate_keystrokes("up");
    press("2", &mut vcx);
    press("3", &mut vcx);
    vcx.simulate_keystrokes("x");
    press("s", &mut vcx);
    assert!(!on_disk().contains('x'));
    for name in ["three.txt", "four.txt"] {
        vcx.simulate_keystrokes("f2");
        settle(&mut vcx);
        press("a", &mut vcx);
        vcx.simulate_input(name);
        vcx.simulate_keystrokes("enter");
        let renamed = format!("explorer-entry-{name}").leak();
        wait_until(&mut vcx, name, |vcx| vcx.debug_bounds(renamed).is_some());
    }
}

#[gpui::test]
fn typed_text_outlasts_a_crash_until_it_is_saved_undone_or_given_up(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    let stored = |name| {
        let document = rt.open_editor_document(&api.project_id, &api.file(name));
        document.unwrap().buffer.content
    };
    let is_stored = || {
        let files = rt.engine().database().unsaved_editor_files(&api.project_id);
        !files.unwrap().is_empty()
    };
    let pass = |vcx: &mut VisualTestContext, millis| {
        vcx.executor().advance_clock(Duration::from_millis(millis));
        settle(vcx);
    };
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("home a", &mut vcx);
    pass(&mut vcx, 900);
    assert!(!is_stored());
    pass(&mut vcx, 200);
    wait_until(&mut vcx, "a copy", |_| stored("one.txt") == "one\na");
    vcx.simulate_keystrokes("backspace");
    wait_until(&mut vcx, "no copy of saved text", |_| !is_stored());
    for _ in 0..6 {
        vcx.simulate_keystrokes("b");
        pass(&mut vcx, 900);
    }
    wait_until(&mut vcx, "a copy while typing", |_| is_stored());
    press("s", &mut vcx);
    wait_until(&mut vcx, "the save", |_| !is_stored());
    vcx.simulate_keystrokes("c");
    fs::write(api.path.join("one.txt"), "changed\n").unwrap();
    pass(&mut vcx, 1000);
    wait_until(&mut vcx, "the last copy", |_| is_stored());
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());
    let settings = rt.settings();
    settings.clear_editor_open_tabs(&api.project_id).unwrap();

    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    let conflict = "code-overwrite-disk";
    wait_until(&mut vcx, conflict, |vcx| {
        vcx.debug_bounds(conflict).is_some()
    });
    assert_eq!(copied_text(&mut vcx), "one\nbbbbbbc");
    assert_eq!(state.read_with(&vcx, |s, _| s.unsaved_files().count), 1);
    vcx.simulate_keystrokes("d");
    ask_to_quit(&state, &mut vcx);
    click(&mut vcx, "confirm-quit-stop");
    pass(&mut vcx, 5000);
    assert!(!is_stored());
}

#[gpui::test]
fn one_file_on_both_sides_has_one_text(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    let saved = || fs::read_to_string(api.path.join("one.txt")).unwrap();
    let is_unsaved = |vcx: &VisualTestContext| state.read_with(vcx, |s, _| s.unsaved_files().count);
    open(&state, api.file("one.txt"), &mut vcx);
    press("\\", &mut vcx);
    assert_eq!(
        sides(&state, &vcx),
        [side(&["one.txt"], false), side(&["one.txt"], true)]
    );
    vcx.simulate_keystrokes("a");
    vcx.simulate_keystrokes("f6");
    settle(&mut vcx);
    vcx.simulate_keystrokes("b");
    settle(&mut vcx);
    assert_eq!(is_unsaved(&vcx), 1);
    press("s", &mut vcx);
    wait_until(&mut vcx, "both letters in the file", |_| {
        saved().contains('a') && saved().contains('b')
    });

    vcx.simulate_keystrokes("end c");
    vcx.simulate_keystrokes("f6");
    settle(&mut vcx);
    press("z", &mut vcx);
    assert_eq!(is_unsaved(&vcx), 0);
    vcx.simulate_keystrokes("d");
    settle(&mut vcx);
    press("w", &mut vcx);
    assert_eq!(sides(&state, &vcx), [side(&["one.txt"], true)]);
    assert_eq!(is_unsaved(&vcx), 1);
    press("w", &mut vcx);
    assert_eq!(sides(&state, &vcx), [side(&["one.txt"], true)]);
}

#[gpui::test]
fn tabs_move_between_sides_by_keyboard_and_come_back(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    for name in ["one.txt", "two.txt", "long.txt"] {
        open(&state, api.file(name), &mut vcx);
    }
    press("alt-right", &mut vcx);
    let moved = [
        side(&["one.txt", "two.txt"], false),
        side(&["long.txt"], true),
    ];
    assert_eq!(sides(&state, &vcx), moved);
    vcx.simulate_keystrokes("f6");
    press("shift-pageup", &mut vcx);
    let reordered = [
        side(&["two.txt", "one.txt"], true),
        side(&["long.txt"], false),
    ];
    assert_eq!(sides(&state, &vcx), reordered);
    for (tab, name) in [
        ("editor-tab-left-1", "one.txt"),
        ("editor-tab-right-0", "long.txt"),
        ("editor-tab-left-0", "two.txt"),
    ] {
        click(&mut vcx, tab);
        vcx.simulate_keystrokes("q");
        press("s", &mut vcx);
        wait_until(&mut vcx, "the letter in the clicked file", |_| {
            fs::read_to_string(api.path.join(name))
                .unwrap()
                .contains('q')
        });
    }

    switch(&state, &web, &mut vcx);
    assert_eq!(sides(&state, &vcx), [side(&[], true)]);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    assert_eq!(sides(&state, &vcx), reordered);
}

fn drag(from: &'static str, to: Point<Pixels>, vcx: &mut VisualTestContext) {
    let start = vcx.debug_bounds(from).unwrap().center();
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    for step in [start + point(px(8.0), px(0.0)), to, to] {
        vcx.simulate_mouse_move(step, MouseButton::Left, Modifiers::default());
        settle(vcx);
    }
}

fn drop_at(at: Point<Pixels>, vcx: &mut VisualTestContext) {
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    settle(vcx);
}

#[gpui::test]
fn dragging_a_tab_moves_it_and_a_drop_nowhere_changes_nothing(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    for name in ["one.txt", "two.txt", "long.txt"] {
        open(&state, api.file(name), &mut vcx);
    }
    let whole = vcx.debug_bounds("editor-side-left").unwrap();
    let right_edge = point(whole.right() - px(40.0), whole.center().y);
    let as_opened = [side(&["one.txt", "two.txt", "long.txt"], true)];

    drag("editor-tab-left-0", right_edge, &mut vcx);
    assert!(vcx.debug_bounds("editor-tab-landing").is_some());
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("editor-tab-landing").is_none());
    drop_at(right_edge, &mut vcx);
    assert_eq!(sides(&state, &vcx), as_opened);

    for nowhere in [whole.center(), point(px(20.0), px(400.0))] {
        drag("editor-tab-left-0", right_edge, &mut vcx);
        vcx.simulate_mouse_move(nowhere, MouseButton::Left, Modifiers::default());
        settle(&mut vcx);
        assert!(vcx.debug_bounds("editor-tab-landing").is_none());
        drop_at(nowhere, &mut vcx);
        assert_eq!(sides(&state, &vcx), as_opened);
    }

    drag("editor-tab-left-0", right_edge, &mut vcx);
    drop_at(right_edge, &mut vcx);
    let split = [
        side(&["two.txt", "long.txt"], false),
        side(&["one.txt"], true),
    ];
    assert_eq!(sides(&state, &vcx), split);

    let first = vcx.debug_bounds("editor-tab-left-0").unwrap();
    let before_first = point(first.left() + px(4.0), first.center().y);
    drag("editor-tab-left-1", before_first, &mut vcx);
    drop_at(before_first, &mut vcx);
    drag("editor-tab-right-0", before_first, &mut vcx);
    drop_at(before_first, &mut vcx);
    assert_eq!(
        sides(&state, &vcx),
        [side(&["one.txt", "long.txt", "two.txt"], true)]
    );
}

#[gpui::test]
fn closing_all_tabs_asks_about_unsaved_text_before_any_tab_closes(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    for name in ["one.txt", "two.txt", "long.txt"] {
        open(&state, api.file(name), &mut vcx);
    }
    let on_disk = |name: &str| fs::read_to_string(api.path.join(name)).unwrap();
    let close_all = |vcx: &mut VisualTestContext| {
        let tab = vcx.debug_bounds("editor-tab-left-0").unwrap().center();
        vcx.simulate_mouse_down(tab, MouseButton::Right, Modifiers::default());
        settle(vcx);
        click(vcx, "tab-ctx-close-all");
    };
    let asks = |vcx: &mut VisualTestContext| vcx.debug_bounds("editor-close-question").is_some();
    for tab in ["editor-tab-left-0", "editor-tab-left-1"] {
        click(&mut vcx, tab);
        vcx.simulate_input("typed ");
        settle(&mut vcx);
    }

    close_all(&mut vcx);
    assert!(asks(&mut vcx));
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert!(!asks(&mut vcx));
    assert_eq!(sides(&state, &vcx)[0].0.len(), 3);
    state.update(&mut vcx, |state, cx| {
        state.close_resource_tabs(&api.project_id, &api.file("one.txt"), cx);
    });
    assert_eq!(state.read_with(&vcx, |s, _| s.unsaved_files().count), 2);

    close_all(&mut vcx);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert!(asks(&mut vcx));
    click(&mut vcx, "editor-close-discard");
    wait_until(&mut vcx, "every tab to close", |vcx| {
        state.read_with(vcx, |state, _| state.editor_tabs.is_empty())
    });
    assert!(on_disk("one.txt").contains("typed "));
    assert_eq!(on_disk("two.txt"), "two\n");
}

#[gpui::test]
fn a_moved_file_keeps_its_tabs_and_never_replaces_another(cx: &mut TestAppContext) {
    let (_base, _rt, api, web, state, mut vcx) = two_folders(cx);
    fs::create_dir_all(api.path.join("docs")).unwrap();
    fs::write(api.path.join("docs/two.txt"), "other").unwrap();
    switch(&state, &web, &mut vcx);
    switch(&state, &api, &mut vcx);
    for name in ["two.txt", "one.txt"] {
        open(&state, api.file(name), &mut vcx);
    }
    press("\\", &mut vcx);
    let place = |path: &'static str, vcx: &mut VisualTestContext| {
        wait_until(vcx, path, |vcx| vcx.debug_bounds(path).is_some());
        vcx.debug_bounds(path).unwrap().center()
    };
    let docs = place("explorer-entry-docs", &mut vcx);

    drag("explorer-entry-two.txt", docs, &mut vcx);
    drop_at(docs, &mut vcx);
    wait_until(&mut vcx, "the refusal", |vcx| {
        state.read_with(vcx, |state, _| state.message_list.has_unread())
    });
    let text = |path: &str| fs::read_to_string(api.path.join(path)).unwrap();
    assert_eq!(
        (text("two.txt"), text("docs/two.txt")),
        ("two\n".into(), "other".into())
    );

    drag("explorer-entry-one.txt", docs, &mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    drop_at(docs, &mut vcx);
    let empty = point(docs.x, px(500.0));
    drag("explorer-entry-one.txt", empty, &mut vcx);
    drop_at(empty, &mut vcx);
    assert!(api.path.join("one.txt").exists());

    click(&mut vcx, "explorer-entry-two.txt");
    vcx.simulate_keystrokes("up");
    press("x", &mut vcx);
    vcx.simulate_keystrokes("home");
    press("v", &mut vcx);
    let moved = "explorer-entry-docs/one.txt";
    wait_until(&mut vcx, moved, |vcx| vcx.debug_bounds(moved).is_some());
    assert!(!api.path.join("one.txt").exists());
    let paths = state.read_with(&vcx, |state, _| {
        let sides = state.shown_editor_sides().into_iter();
        let tabs = sides.flat_map(|side| side.tabs);
        let files = tabs.filter_map(|tab| Some(tab.kind.project_resource()?.1.clone()));
        files.map(|file| file.relative_path).collect::<Vec<_>>()
    });
    assert_eq!(
        paths.iter().filter(|path| *path == "docs/one.txt").count(),
        2
    );
    assert!(!paths.contains(&"one.txt".to_owned()));
}

#[gpui::test]
fn a_copied_file_gets_a_free_name(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, _, mut vcx) = two_folders(cx);
    let bytes = [0, 159, 146, 150];
    fs::write(api.path.join("one.txt"), bytes).unwrap();
    let row = |name: &'static str, vcx: &mut VisualTestContext| {
        wait_until(vcx, name, |vcx| vcx.debug_bounds(name).is_some());
        vcx.debug_bounds(name).unwrap().center()
    };
    let menu = |name, entry, vcx: &mut VisualTestContext| {
        let at = row(name, vcx);
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        settle(vcx);
        click(vcx, entry);
    };
    menu("explorer-entry-one.txt", "file-ctx-copy", &mut vcx);
    menu("explorer-entry-one.txt", "file-ctx-paste", &mut vcx);
    row("explorer-entry-one copy.txt", &mut vcx);
    press("v", &mut vcx);
    row("explorer-entry-one copy 2.txt", &mut vcx);
    let copy = api.path.join("one copy 2.txt");
    assert_eq!(fs::read(copy).unwrap(), bytes);
}

#[gpui::test(iterations = 8)]
fn text_typed_and_saved_while_its_file_moves_goes_along(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    fs::create_dir_all(api.path.join("docs")).unwrap();
    fs::create_dir_all(api.path.join("hollow/.git")).unwrap();
    open(&state, api.file("one.txt"), &mut vcx);
    let hollow = "explorer-entry-hollow";
    wait_until(&mut vcx, hollow, |vcx| vcx.debug_bounds(hollow).is_some());
    click(&mut vcx, hollow);
    vcx.simulate_keystrokes("delete");
    wait_until(&mut vcx, "the refusal", |vcx| {
        state.read_with(vcx, |state, _| state.message_list.has_unread())
    });
    assert!(vcx.debug_bounds("explorer-trash-question").is_none());

    let docs = vcx.debug_bounds("explorer-entry-docs").unwrap().center();
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap().center();
    drag("explorer-entry-one.txt", docs, &mut vcx);
    vcx.update(|window, cx| {
        let mut mouse = |position, is_down| {
            let (button, modifiers) = (MouseButton::Left, Modifiers::default());
            let event = if is_down {
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                })
            } else {
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                })
            };
            window.dispatch_event(event, cx);
            window.draw(cx).clear(cx);
        };
        mouse(docs, false);
        mouse(body, true);
        mouse(body, false);
        let save = if cfg!(target_os = "macos") {
            "cmd-s"
        } else {
            "ctrl-s"
        };
        for key in ["q", save, "z"] {
            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            window.draw(cx).clear(cx);
        }
    });
    let read = |path: &str| fs::read_to_string(api.path.join(path)).unwrap_or_default();
    wait_until(&mut vcx, "the first save in the new folder", |_| {
        read("docs/one.txt").contains('q')
    });
    vcx.simulate_keystrokes("k");
    press("s", &mut vcx);
    wait_until(&mut vcx, "the later text in the new folder", |vcx| {
        read("docs/one.txt").contains("qzk")
            && state.read_with(vcx, |state, _| state.unsaved_files().count) == 0
    });
    assert!(!api.path.join("one.txt").exists());
    let stored = rt.engine().database().unsaved_editor_files(&api.project_id);
    assert!(stored.unwrap().is_empty());
}

#[gpui::test]
fn text_outlasts_a_deleted_file_and_a_save_during_a_save(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    let on_disk = || fs::read_to_string(api.path.join("one.txt")).unwrap_or_default();
    let is_unsaved =
        |vcx: &VisualTestContext| state.read_with(vcx, |s, _| s.unsaved_files().count) == 1;
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("home a", &mut vcx);
    vcx.update(|window, cx| {
        let save = if cfg!(target_os = "macos") {
            "cmd-s"
        } else {
            "ctrl-s"
        };
        for key in [save, "b", save] {
            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        }
    });
    wait_until(&mut vcx, "the second save", |vcx| {
        on_disk().contains("ab") && !is_unsaved(vcx)
    });

    type_text("c", &mut vcx);
    fs::remove_file(api.path.join("one.txt")).unwrap();
    press("shift-f", &mut vcx);
    press("s", &mut vcx);
    let reload = "code-reload-disk";
    wait_until(&mut vcx, reload, |vcx| vcx.debug_bounds(reload).is_some());
    vcx.simulate_resize(size(px(720.0), px(800.0)));
    settle(&mut vcx);
    let [reload, body] =
        [reload, "code-tab-editor-body"].map(|part| vcx.debug_bounds(part).unwrap());
    assert!(reload.bottom() < px(200.0) && body.size.height > px(300.0));
    vcx.simulate_click(reload.center(), Modifiers::default());
    settle(&mut vcx);
    assert!(is_unsaved(&vcx));
    click(&mut vcx, "code-overwrite-disk");
    wait_until(&mut vcx, "the file with its text", |vcx| {
        on_disk().contains("abc") && !is_unsaved(vcx)
    });

    fs::remove_file(api.path.join("one.txt")).unwrap();
    fs::create_dir(api.path.join("one.txt")).unwrap();
    type_text("d", &mut vcx);
    state.update(&mut vcx, |s, _| s.toasts.clear());
    press("s", &mut vcx);
    let errors = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| s.toasts.iter().filter(|t| t.is_error).count())
    };
    wait_until(&mut vcx, "the failed save", |vcx| errors(vcx) > 0);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    assert_eq!(errors(&vcx), 1);

    fs::remove_dir(api.path.join("one.txt")).unwrap();
    press("s", &mut vcx);
    wait_until(&mut vcx, "the way to write the file", |vcx| {
        vcx.debug_bounds("code-overwrite-disk").is_some()
    });
    click(&mut vcx, "code-overwrite-disk");
    wait_until(&mut vcx, "the saved file", |vcx| !is_unsaved(vcx));
    assert_eq!(errors(&vcx), 0, "a save that worked takes the failure away");
}

#[gpui::test]
fn an_open_folder_lists_its_files_when_a_refresh_follows_at_once(cx: &mut TestAppContext) {
    let (_base, _rt, _api, web, state, mut vcx) = two_folders(cx);
    fs::create_dir_all(web.path.join("docs")).unwrap();
    fs::write(web.path.join("docs/notes.txt"), "notes").unwrap();
    state.update(&mut vcx, |state, cx| {
        state.create_chat_in_project(&web.project_id, cx);
    });
    state.update(&mut vcx, |state, cx| {
        state.open_file_tab(web.file("docs/notes.txt"), cx);
    });
    state.update(&mut vcx, |state, cx| {
        state.git_revision += 1;
        cx.notify();
    });
    settle(&mut vcx);
    let notes = "explorer-entry-docs/notes.txt";
    wait_until(&mut vcx, notes, |vcx| vcx.debug_bounds(notes).is_some());
}

#[gpui::test]
fn a_file_renamed_to_the_name_of_a_deleted_one_leaves_its_unsaved_text(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("q", &mut vcx);
    fs::remove_file(api.path.join("one.txt")).unwrap();

    rename_two_to_one(&mut vcx);
    wait_until(&mut vcx, "the message about the kept text", |vcx| {
        state.read_with(vcx, |state, _| state.message_list.has_unread())
    });
    assert!(!api.path.join("two.txt").exists());
    assert!(copied_text(&mut vcx).contains('q'));
}

#[gpui::test]
fn the_menu_key_opens_the_menu_of_the_selected_file(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, _state, mut vcx) = two_folders(cx);
    click(&mut vcx, "explorer-entry-one.txt");
    for key in ["shift-f10", "menu"] {
        vcx.simulate_keystrokes("end");
        vcx.simulate_keystrokes(key);
        settle(&mut vcx);
        assert!(vcx.debug_bounds("file-ctx-rename").is_some(), "{key}");
        vcx.simulate_keystrokes("escape");
        settle(&mut vcx);
    }
    vcx.simulate_keystrokes("end shift-f10");
    settle(&mut vcx);
    click(&mut vcx, "file-ctx-rename");
    press("a", &mut vcx);
    vcx.simulate_input("last.txt");
    vcx.simulate_keystrokes("enter");
    wait_until(&mut vcx, "the new name of the last file", |_| {
        api.path.join("last.txt").exists() && !api.path.join("two.txt").exists()
    });
}

#[gpui::test]
fn a_renamed_file_takes_unsaved_text_along_also_of_a_tab_not_shown_yet(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    let database = rt.engine().database();
    let stored = || database.unsaved_editor_files(&api.project_id).unwrap();
    open(&state, api.file("two.txt"), &mut vcx);
    type_text("end a", &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    wait_until(&mut vcx, "the kept text", |_| !stored().is_empty());
    open(&state, api.file("long.txt"), &mut vcx);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());

    let rename = |from: &'static str, to: &str, vcx: &mut VisualTestContext| {
        wait_until(vcx, from, |vcx| vcx.debug_bounds(from).is_some());
        click(vcx, "explorer-entry-long.txt");
        vcx.simulate_keystrokes("end f2");
        settle(vcx);
        press("a", vcx);
        vcx.simulate_input(to);
        vcx.simulate_keystrokes("enter");
        wait_until(vcx, "the new name", |_| api.path.join(to).exists());
    };
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    rename("explorer-entry-two.txt", "x.txt", &mut vcx);
    wait_until(&mut vcx, "the text under the new name", |_| {
        stored() == [api.file("x.txt")]
    });
    open(&state, api.file("x.txt"), &mut vcx);
    type_text("end b", &mut vcx);
    rename("explorer-entry-x.txt", "y.txt", &mut vcx);
    settle(&mut vcx);
    open(&state, api.file("y.txt"), &mut vcx);
    let text = copied_text(&mut vcx);
    assert!(text.contains('a') && text.contains('b'), "{text}");
    press("s", &mut vcx);
    wait_until(&mut vcx, "the save under the new name", |_| {
        fs::read_to_string(api.path.join("y.txt")).is_ok_and(|saved| saved == text)
    });
    wait_until(&mut vcx, "no text left behind", |_| stored().is_empty());
}

#[gpui::test]
fn a_renamed_folder_takes_unsaved_text_along_also_of_a_tab_not_shown_yet(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    fs::create_dir_all(api.path.join("docs/deep")).unwrap();
    fs::write(api.path.join("docs/one.txt"), "one\n").unwrap();
    fs::write(api.path.join("docs/deep/two.txt"), "two\n").unwrap();
    let stored = || {
        rt.engine()
            .database()
            .unsaved_editor_files(&api.project_id)
            .unwrap()
    };
    open(&state, api.file("docs/one.txt"), &mut vcx);
    type_text("end a", &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    wait_until(&mut vcx, "the kept text", |_| !stored().is_empty());
    open(&state, api.file("docs/deep/two.txt"), &mut vcx);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());

    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    let docs = "explorer-entry-docs";
    wait_until(&mut vcx, docs, |vcx| vcx.debug_bounds(docs).is_some());
    type_text("end b", &mut vcx);
    click(&mut vcx, docs);
    vcx.simulate_keystrokes("f2");
    settle(&mut vcx);
    press("a", &mut vcx);
    vcx.simulate_input("notes");
    vcx.simulate_keystrokes("enter");
    let two = "explorer-entry-notes/deep/two.txt";
    wait_until(&mut vcx, two, |vcx| vcx.debug_bounds(two).is_some());
    assert!(!api.path.join("docs").exists());
    assert_eq!(stored(), [api.file("notes/one.txt")]);
    assert_eq!(state.read_with(&vcx, |s, _| s.unsaved_files().count), 2);

    for (file, text) in [("notes/deep/two.txt", 'b'), ("notes/one.txt", 'a')] {
        open(&state, api.file(file), &mut vcx);
        assert!(copied_text(&mut vcx).contains(text));
        press("s", &mut vcx);
        wait_until(&mut vcx, "the save under the new name", |_| {
            fs::read_to_string(api.path.join(file)).is_ok_and(|saved| saved.contains(text))
        });
    }
    wait_until(&mut vcx, "no text left behind", |_| stored().is_empty());
    let tabs = state.read_with(&vcx, |s, _| s.editor_tabs.len());
    assert_eq!(tabs, 2);
}

#[gpui::test]
fn a_setting_of_a_project_wins_there_and_nowhere_else(cx: &mut TestAppContext) {
    let (_base, _rt, api, web, state, mut vcx) = two_folders(cx);
    let final_newline = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| {
            s.is_editor_option_on("files.insertFinalNewline")
        })
    };
    press(",", &mut vcx);
    click(&mut vcx, "editor-options-search");
    vcx.simulate_input("final newline");
    settle(&mut vcx);
    click(&mut vcx, "editor-options-workspace");
    click(&mut vcx, "option-toggle-files.insertFinalNewline");
    assert!(final_newline(&vcx));
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| {
        s.save_project_editor_setting("files.autoSave", Some(&"afterDelay".into()), cx);
    });
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("x", &mut vcx);
    switch(&state, &web, &mut vcx);
    assert!(!final_newline(&vcx));
    vcx.executor().advance_clock(Duration::from_secs(2));
    wait_until(&mut vcx, "the file of the other project is saved", |_| {
        fs::read_to_string(api.path.join("one.txt")).unwrap() != "one\n"
    });
    open(&state, web.file("one.txt"), &mut vcx);
    type_text("x", &mut vcx);
    switch(&state, &api, &mut vcx);
    assert!(final_newline(&vcx));
    vcx.executor().advance_clock(Duration::from_secs(2));
    settle(&mut vcx);
    let untouched = fs::read_to_string(web.path.join("one.txt")).unwrap();
    assert_eq!(untouched, "one\n");
}

#[gpui::test]
fn a_repository_is_cloned_from_the_welcome_page_and_opened(cx: &mut TestAppContext) {
    let (base, _, api, _, state, mut vcx) = two_folders(cx);
    let mut init = std::process::Command::new("git");
    init.args(["init", "-q"]).current_dir(&api.path);
    assert!(init.status().unwrap().success());
    vcx.dispatch_action(ShowWelcome);
    settle(&mut vcx);
    click(&mut vcx, "welcome-clone");
    vcx.simulate_input(&api.path.to_string_lossy());
    vcx.simulate_keystrokes("enter");
    let into = base.join("clones");
    fs::create_dir(&into).unwrap();
    let chosen = into.clone();
    vcx.simulate_path_prompt_response(move |_| Some(vec![chosen]));
    wait_until(&mut vcx, "asked to open the clone", |vcx| {
        state.read_with(vcx, |s, _| {
            let mut asked = s.toasts.iter();
            asked.any(|toast| matches!(toast.action, Some(MessageAction::OpenFolder(..))))
        })
    });
    assert!(into.join("api/.git").is_dir());
    let toast = state.read_with(&vcx, |s, _| s.toasts.last().unwrap().id);
    click(&mut vcx, format!("toast-action-{toast}").leak());
    let opened = state.read_with(&vcx, |s, _| s.active_project.clone().unwrap().id);
    assert!(opened != api.project_id);
}

#[gpui::test]
fn a_file_that_could_not_be_opened_is_read_again(cx: &mut TestAppContext) {
    let (_base, _rt, api, _web, state, mut vcx) = two_folders(cx);
    fs::write(api.path.join("one.txt"), "not\0text\n").unwrap();
    state.update(&mut vcx, |s, cx| s.open_file_tab(api.file("one.txt"), cx));
    settle(&mut vcx);
    fs::write(api.path.join("one.txt"), "good\n").unwrap();
    wait_until(&mut vcx, "the first try", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_none()
    });
    open(&state, api.file("one.txt"), &mut vcx);
    assert_eq!(copied_text(&mut vcx), "good\n");
}

#[gpui::test]
fn an_untitled_file_outlasts_quitting_and_is_saved_where_you_choose(cx: &mut TestAppContext) {
    let (base, rt, api, web, state, mut vcx) = two_folders(cx);
    let on_disk = |path: &str| fs::read_to_string(api.path.join(path)).unwrap_or_default();
    let choose = |path: PathBuf, vcx: &mut VisualTestContext| {
        wait_until(vcx, "the save dialog", |vcx| vcx.did_prompt_for_new_path());
        vcx.simulate_new_path_selection(|_| Some(path));
        settle(vcx);
    };
    press("n", &mut vcx);
    press("n", &mut vcx);
    let both = ["Untitled-1", "Untitled-2"];
    assert_eq!(shown(&state, &vcx), tabs(&both, "Untitled-2"));
    type_text("a", &mut vcx);
    switch(&state, &web, &mut vcx);
    switch(&state, &api, &mut vcx);
    type_text("end b", &mut vcx);
    let unsaved = |vcx: &VisualTestContext| state.read_with(vcx, |s, _| s.unsaved_files().count);
    assert_eq!(unsaved(&vcx), 0);
    state.update(&mut vcx, |s, _| s.flush_editor_tabs());
    vcx.quit();

    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&both, "Untitled-2"));
    state.update(&mut vcx, |s, cx| {
        s.git_revision = s.git_revision.wrapping_add(1);
        cx.notify();
    });
    settle(&mut vcx);
    assert!(vcx.debug_bounds("code-save-as").is_none());
    assert_eq!(copied_text(&mut vcx), "ab");
    press("s", &mut vcx);
    choose(base.join("outside.txt"), &mut vcx);
    wait_until(&mut vcx, "the refusal", |vcx| {
        state.read_with(vcx, |s, _| s.toasts.iter().any(|toast| toast.is_error))
    });
    assert!(!base.join("outside.txt").exists());
    press("shift-s", &mut vcx);
    choose(api.path.join("two.txt"), &mut vcx);
    wait_until(&mut vcx, "the replaced file", |_| {
        on_disk("two.txt") == "ab"
    });
    settle(&mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["Untitled-1", "two.txt"], "two.txt")
    );

    vcx.simulate_keystrokes("end c");
    press("shift-s", &mut vcx);
    choose(api.path.join("new.rs"), &mut vcx);
    wait_until(&mut vcx, "the new file", |_| on_disk("new.rs") == "abc");
    assert_eq!(on_disk("two.txt"), "ab");
    click(&mut vcx, "editor-tab-left-0");
    type_text("d", &mut vcx);
    press("w", &mut vcx);
    click(&mut vcx, "editor-close-save");
    choose(api.path.join("last.txt"), &mut vcx);
    wait_until(&mut vcx, "the closed tab", |vcx| {
        shown(&state, vcx) == tabs(&["new.rs"], "new.rs")
    });
    assert_eq!(on_disk("last.txt"), "d");
    let kept = || {
        rt.engine()
            .database()
            .unsaved_editor_files(&api.project_id)
            .unwrap()
    };
    assert_eq!(kept(), []);

    for _ in 0..13 {
        press("n", &mut vcx);
        type_text("e", &mut vcx);
        vcx.executor().advance_clock(Duration::from_secs(1));
        settle(&mut vcx);
    }
    wait_until(&mut vcx, "the file quitting asks about", |vcx| {
        state.read_with(vcx, |s, _| s.unsaved_files().count) == 1
    });
    assert_eq!(kept().len(), 12);
}

#[gpui::test]
fn a_save_cut_off_by_a_crash_leaves_the_text_and_no_stray_file(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("kept", &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    let unsaved = || {
        rt.engine()
            .database()
            .unsaved_editor_files(&api.project_id)
            .unwrap()
    };
    wait_until(&mut vcx, "the copy", |_| unsaved().len() == 1);

    let stray = ".one.txt.sage-cut-off.tmp";
    fs::write(api.path.join(stray), "half").unwrap();
    rt.engine()
        .database()
        .set_editor_pending_temp(&api.project_id, &api.file("one.txt"), stray)
        .unwrap();
    let on_disk = fs::read(api.path.join("one.txt")).unwrap();

    rt.finish_interrupted_saves();

    assert!(!api.path.join(stray).exists());
    assert_eq!(unsaved(), [api.file("one.txt")]);
    assert_eq!(fs::read(api.path.join("one.txt")).unwrap(), on_disk);
    assert_eq!(
        rt.engine()
            .database()
            .roots_with_interrupted_saves()
            .unwrap(),
        []
    );
}

#[gpui::test]
fn switching_hosts_keeps_unsaved_local_file_edits_and_undo(cx: &mut TestAppContext) {
    let (_base, rt, api, _web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    vcx.simulate_keystrokes("end");
    type_text("a", &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(2));
    wait_until(&mut vcx, "kept copy after typing a", |_| {
        rt.engine()
            .database()
            .unsaved_editor_files(&api.project_id)
            .unwrap()
            .len()
            == 1
    });

    type_text("bcd", &mut vcx);
    let remote =
        sage_host_protocol::id::HostId::Remote(sage_host_protocol::id::HostInstanceId::new());
    state.update(&mut vcx, |s, cx| s.switch_host(remote, cx));
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.unsaved_files().count),
        1,
        "unsaved local file must still be counted while viewing remote host"
    );

    state.update(&mut vcx, |s, cx| {
        s.switch_host(sage_host_protocol::id::HostId::Local, cx);
    });
    wait_until(&mut vcx, "editor body back on local", |vcx| {
        vcx.debug_bounds("code-tab-editor-body").is_some()
    });
    click(&mut vcx, "code-tab-editor-body");
    press("a", &mut vcx);
    press("c", &mut vcx);
    let text = vcx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert_eq!(text, "one\nabcd");

    press("z", &mut vcx);
    press("a", &mut vcx);
    press("c", &mut vcx);
    let after_undo = vcx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert_ne!(after_undo, "one\nabcd", "undo history must remain intact");
}
