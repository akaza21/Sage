//! Each folder keeps its own open Editor files, and unsaved text survives a folder switch.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
};
use sage_domain::chat::WorkbenchWindowMode::Editor;
use sage_domain::resource::ResourceRef;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::shell::close_guard::confirm_quit_text;
use sage_gpui::state::{ActiveOverlay, UnsavedFiles, WorkbenchState};
use sage_workbench_store::{EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs};
use uuid::Uuid;

#[cfg(target_os = "macos")]
const SAVE: &str = "cmd-s";
#[cfg(not(target_os = "macos"))]
const SAVE: &str = "ctrl-s";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
    TempDir,
    BackendRuntime,
    Folder,
    Folder,
    Entity<WorkbenchState>,
    VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = TempDir(std::env::temp_dir().join(format!("sage-folder-tabs-{}", Uuid::new_v4())));
    let rt = BackendRuntime::open_in(base.0.join("profile")).unwrap();
    let web = add_folder(&rt, &base.0, "web");
    let api = add_folder(&rt, &base.0, "api");
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    (base, rt, api, web, state, vcx)
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn wait_until(
    vcx: &mut VisualTestContext,
    why: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(vcx) {
        assert!(Instant::now() < deadline, "timed out waiting for: {why}");
        settle(vcx);
        std::thread::sleep(Duration::from_millis(10));
    }
    settle(vcx);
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
fn the_cursor_and_scroll_place_come_back(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("long.txt"), &mut vcx);
    state.update(&mut vcx, |s, cx| {
        s.editor_pending_line = Some((api.file("long.txt"), 300));
        cx.notify();
    });
    wait_until(&mut vcx, "the cursor at line 300", |vcx| {
        vcx.debug_bounds("code-tab-cursor-300-1").is_some()
    });
    let place = |state: &Entity<WorkbenchState>, vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| s.editor_tabs[0].place)
    };
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    let left_at = place(&state, &vcx);
    assert!(left_at.scroll_top < -1000.0, "{left_at:?}");

    switch(&state, &web, &mut vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    let (state, mut vcx) = open_window(&rt, cx);
    switch(&state, &api, &mut vcx);
    wait_until(&mut vcx, "the cursor back at line 300", |vcx| {
        vcx.debug_bounds("code-tab-cursor-300-1").is_some()
    });
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut vcx);
    assert_eq!(place(&state, &vcx), left_at);
}

#[gpui::test]
fn unsaved_text_waits_in_its_folder_and_is_counted(cx: &mut TestAppContext) {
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
    let sign = vcx.debug_bounds("editor-unsaved-elsewhere").unwrap();
    vcx.simulate_click(sign.center(), Modifiers::default());
    settle(&mut vcx);
    assert_eq!(shown(&state, &vcx), tabs(&["one.txt"], "one.txt"));
    assert_eq!(unsaved(&state, &vcx), (one, none.clone()));

    type_text(SAVE, &mut vcx);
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
fn quitting_asks_about_unsaved_files_of_another_folder(cx: &mut TestAppContext) {
    let (_base, _rt, api, web, state, mut vcx) = two_folders(cx);
    open(&state, api.file("one.txt"), &mut vcx);
    type_text("x", &mut vcx);
    switch(&state, &web, &mut vcx);
    vcx.update(|window, cx| {
        sage_gpui::shell::close_guard::handle_explicit_quit(&state, window, cx);
    });
    settle(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.overlay, Some(ActiveOverlay::ConfirmQuit));
        let (title, detail) = confirm_quit_text(0, &s.unsaved_files(), false);
        assert_eq!(title, "1 file is not saved");
        assert!(detail.contains("in api"), "{detail}");
    });
    let (title, detail) = confirm_quit_text(
        2,
        &UnsavedFiles {
            count: 3,
            folders: vec!["api".into(), "web".into()],
        },
        true,
    );
    assert_eq!(title, "2 agents are still working");
    assert!(detail.contains("3 files are not saved. Quitting loses the changes in api, web."));
}

#[gpui::test]
fn stored_tabs_keep_two_sides_and_drop_what_is_gone(cx: &mut TestAppContext) {
    let (_base, rt, api, web, state, mut vcx) = two_folders(cx);
    let file = |resource| SavedEditorTab::File {
        resource,
        place: EditorPlace::default(),
    };
    let mut saved = SavedEditorTabs {
        active_side: SavedEditorSide {
            tabs: vec![file(web.file("gone.txt")), file(web.file("one.txt"))],
            active: Some(1),
        },
        other_side: Some(SavedEditorSide {
            tabs: vec![file(web.file("two.txt")), SavedEditorTab::Settings],
            active: Some(0),
        }),
        right_is_active: true,
    };
    let mut with_foreign_root = saved.clone();
    with_foreign_root
        .active_side
        .tabs
        .insert(1, file(api.file("one.txt")));
    with_foreign_root.active_side.active = Some(2);
    rt.settings()
        .set_editor_open_tabs(&web.project_id, &with_foreign_root)
        .unwrap();
    switch(&state, &web, &mut vcx);
    assert_eq!(
        shown(&state, &vcx),
        tabs(&["gone.txt", "one.txt"], "one.txt")
    );

    state.update(&mut vcx, |s, cx| {
        let first = s.editor_tabs[0].id.clone();
        s.close_editor_tab(&first, cx);
        s.flush_editor_tabs();
    });
    saved.active_side.tabs.remove(0);
    saved.active_side.active = Some(0);
    assert_eq!(
        rt.settings().editor_open_tabs(&web.project_id).unwrap(),
        Some(saved)
    );

    switch(&state, &api, &mut vcx);
    state.update(&mut vcx, |s, cx| {
        for gone in ["one.txt", "two.txt"] {
            s.close_resource_tabs(&web.project_id, &web.file(gone), cx);
        }
        s.flush_editor_tabs();
    });
    let left = rt.settings().editor_open_tabs(&web.project_id).unwrap();
    let left = left.unwrap();
    assert!(left.active_side.tabs.is_empty());
    assert_eq!(left.other_side.unwrap().tabs, [SavedEditorTab::Settings]);
}
