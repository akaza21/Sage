use std::{collections::BTreeMap, fs, time::Duration};

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    NavigationDirection, Point, TestAppContext, VisualTestContext, point, px, size,
};
use sage_domain::{
    chat::WorkbenchWindowMode::{Editor, Surface},
    resource::ResourceRef,
};
use sage_gpui::{
    editor::EditorCommand,
    runtime::{BackendEvent, BackendRuntime},
    shell::WorkbenchView,
    state::{SurfacePage, WorkbenchState},
};
use sage_test_support::TestTempDir;

mod editor_steps;
use editor_steps::{click, settle, wait_until};

fn mouse_btn(down: bool, pos: Point<gpui::Pixels>, vcx: &mut VisualTestContext) {
    vcx.simulate_mouse_move(pos, None, Modifiers::default());
    if down {
        vcx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: pos,
            click_count: 1,
            ..Default::default()
        });
    } else {
        vcx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: pos,
            click_count: 1,
            ..Default::default()
        });
    }
    settle(vcx);
}

#[gpui::test]
fn mouse_down_tab_activation_mru_cycling_scroll_and_explorer_root_click(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-ergonomics");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    rt.settings()
        .set_editor_settings(&BTreeMap::from([(
            "workbench.startupEditor".into(),
            "none".into(),
        )]))
        .unwrap();
    let folder = base.join("repo");
    fs::create_dir_all(folder.join("sub")).unwrap();
    for (p, body) in [
        ("one.txt", "one\n".into()),
        ("two.txt", "two\n".into()),
        ("long.txt", "line\n".repeat(400)),
        ("sub/nested.txt", "nested\n".into()),
    ] {
        fs::write(folder.join(p), body).unwrap();
    }
    let proj = rt.create_project(&folder).unwrap().project.unwrap();
    let root_id = proj.roots[0].id.clone();
    let state: Entity<WorkbenchState> = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s
    });
    let shown = state.clone();
    let win = cx.add_window(move |w, cx| WorkbenchView::new(shown, w, cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| {
        s.open_project_folder(&proj.id, cx);
        s.window_mode = Editor;
        cx.notify();
    });
    settle(&mut vcx);
    let open = |path: &str, vcx: &mut VisualTestContext| {
        let res = ResourceRef {
            root_id: root_id.clone(),
            relative_path: path.into(),
        };
        state.update(vcx, |s, cx| s.open_file_tab(res, cx));
        wait_until(vcx, "editor body", |v| {
            v.debug_bounds("code-tab-editor-body").is_some()
        });
    };
    let active = |vcx: &VisualTestContext| {
        state
            .read_with(vcx, |s, _| {
                let id = s.active_editor_tab_id.as_deref()?;
                s.editor_tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone())
            })
            .unwrap_or_default()
    };

    for name in ["one.txt", "two.txt", "long.txt"] {
        open(name, &mut vcx);
    }
    let first = vcx.debug_bounds("editor-tab-left-0").unwrap().center();
    mouse_btn(true, first, &mut vcx);
    assert_eq!(active(&vcx), "one.txt");
    mouse_btn(false, first, &mut vcx);
    let second = vcx.debug_bounds("editor-tab-left-1").unwrap();
    vcx.simulate_mouse_move(second.center(), None, Modifiers::default());
    settle(&mut vcx);
    let close_two = point(second.right() - px(14.0), second.center().y);
    mouse_btn(true, close_two, &mut vcx);
    assert_eq!(active(&vcx), "one.txt");
    mouse_btn(false, close_two, &mut vcx);
    assert_eq!(
        (
            active(&vcx),
            state.read_with(&vcx, |s, _| s.editor_tabs.len())
        ),
        ("one.txt".into(), 2)
    );

    open("two.txt", &mut vcx);
    mouse_btn(true, first, &mut vcx);
    mouse_btn(false, first, &mut vcx);
    for (keys, want) in [
        ("ctrl-tab", "two.txt"),
        ("ctrl-tab", "long.txt"),
        ("ctrl-shift-tab", "two.txt"),
    ] {
        vcx.simulate_keystrokes(keys);
        settle(&mut vcx);
        assert_eq!(active(&vcx), want, "{keys}");
    }
    vcx.executor().advance_clock(Duration::from_secs(2));
    for (keys, want) in [
        ("ctrl-tab", "one.txt"),
        ("ctrl-pagedown", "long.txt"),
        ("ctrl-pageup", "one.txt"),
    ] {
        vcx.simulate_keystrokes(keys);
        settle(&mut vcx);
        assert_eq!(active(&vcx), want, "{keys}");
    }

    let long_tab = vcx.debug_bounds("editor-tab-left-1").unwrap().center();
    mouse_btn(true, long_tab, &mut vcx);
    mouse_btn(false, long_tab, &mut vcx);
    click(&mut vcx, "code-tab-editor-body");
    vcx.simulate_keystrokes("ctrl-home");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("code-tab-cursor-1-1").is_some());
    for _ in 0..6 {
        vcx.simulate_keystrokes("ctrl-down");
    }
    vcx.executor().advance_clock(Duration::from_millis(350));
    settle(&mut vcx);
    let down_y = state
        .read_with(&vcx, |s, _| s.active_editor_scroll_top())
        .unwrap_or(0.0);
    assert!(down_y < 0.0 && vcx.debug_bounds("code-tab-cursor-1-1").is_some());
    for _ in 0..3 {
        vcx.simulate_keystrokes("ctrl-up");
    }
    vcx.executor().advance_clock(Duration::from_millis(350));
    settle(&mut vcx);
    let up_y = state
        .read_with(&vcx, |s, _| s.active_editor_scroll_top())
        .unwrap_or(0.0);
    assert!(up_y > down_y && vcx.debug_bounds("code-tab-cursor-1-1").is_some());

    wait_until(&mut vcx, "explorer sub", |v| {
        v.debug_bounds("explorer-entry-sub").is_some()
    });
    click(&mut vcx, "explorer-entry-sub");
    vcx.dispatch_action(EditorCommand::NewFile);
    settle(&mut vcx);
    vcx.simulate_input("in_sub.txt");
    vcx.simulate_keystrokes("enter");
    wait_until(&mut vcx, "in_sub.txt", |_| {
        folder.join("sub/in_sub.txt").exists()
    });
    let list = vcx.debug_bounds("explorer-list").unwrap();
    let empty = point(list.center().x, list.bottom() - px(16.0));
    mouse_btn(true, empty, &mut vcx);
    mouse_btn(false, empty, &mut vcx);
    vcx.dispatch_action(EditorCommand::NewFile);
    settle(&mut vcx);
    vcx.simulate_input("in_root.txt");
    vcx.simulate_keystrokes("enter");
    wait_until(&mut vcx, "in_root.txt", |_| {
        folder.join("in_root.txt").exists()
    });

    // Drag-to-reorder after mouse-down activation on a non-active tab.
    let titles = |vcx: &VisualTestContext| -> Vec<String> {
        state.read_with(vcx, |s, _| {
            s.editor_tabs.iter().map(|t| t.title.clone()).collect()
        })
    };
    let before_order = titles(&vcx);
    let last_idx = before_order.len() - 1;
    let first_tab = vcx.debug_bounds("editor-tab-left-0").unwrap().center();
    let last_tab = vcx
        .debug_bounds(format!("editor-tab-left-{last_idx}").leak())
        .unwrap();
    let inactive_first_title = before_order[0].clone();
    assert_ne!(active(&vcx), inactive_first_title);
    vcx.simulate_mouse_move(first_tab, None, Modifiers::default());
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: first_tab,
        click_count: 1,
        ..Default::default()
    });
    settle(&mut vcx);
    assert_eq!(active(&vcx), inactive_first_title);
    let drop_target = point(last_tab.right() - px(4.0), last_tab.center().y);
    vcx.simulate_mouse_move(
        point(first_tab.x + px(12.0), first_tab.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    settle(&mut vcx);
    vcx.simulate_mouse_move(drop_target, Some(MouseButton::Left), Modifiers::default());
    settle(&mut vcx);
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: drop_target,
        click_count: 1,
        ..Default::default()
    });
    settle(&mut vcx);
    let after_order = titles(&vcx);
    assert_eq!(after_order.last(), Some(&inactive_first_title));
    assert_eq!(active(&vcx), inactive_first_title);

    // Mouse Back / Forward navigation across Editor <-> Surface.
    state.update(&mut vcx, |s, cx| {
        s.open_surface_page(SurfacePage::Settings, cx);
    });
    settle(&mut vcx);
    assert_eq!(state.read_with(&vcx, |s, _| s.window_mode), Surface);
    let center = point(px(640.0), px(400.0));
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Navigate(NavigationDirection::Back),
        position: center,
        click_count: 1,
        ..Default::default()
    });
    settle(&mut vcx);
    assert_eq!(state.read_with(&vcx, |s, _| s.window_mode), Editor);
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Navigate(NavigationDirection::Forward),
        position: center,
        click_count: 1,
        ..Default::default()
    });
    settle(&mut vcx);
    assert_eq!(state.read_with(&vcx, |s, _| s.window_mode), Surface);
}

#[gpui::test]
fn quick_a_b_a_project_switch_and_resync_land_on_latest_choice(cx: &mut TestAppContext) {
    use sage_workbench_store::ProjectRegistryStore as _;

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-proj-switch-aba");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let dir_a = base.join("proj-a");
    let dir_b = base.join("proj-b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let proj_a = rt.create_project(&dir_a).unwrap().project.unwrap();
    let proj_b = rt.create_project(&dir_b).unwrap().project.unwrap();
    rt.switch_project(&proj_a.id).unwrap();

    let state: Entity<WorkbenchState> = cx.new(|_| WorkbenchState::new(rt.clone()));
    let shown = state.clone();
    let win = cx.add_window(move |w, cx| WorkbenchView::new(shown, w, cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(proj_a.id.clone())
    );

    // Quick A -> B -> (Resync) -> A without yielding in between must end on A in UI and DB.
    state.update(&mut vcx, |s, cx| {
        s.open_project_folder(&proj_b.id, cx);
        s.handle_backend_event(BackendEvent::Resync, cx);
        s.open_project_folder(&proj_a.id, cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        state.read_with(&vcx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(proj_a.id.clone())
    );
    assert_eq!(
        rt.database().active_project_id().unwrap(),
        Some(proj_a.id.clone())
    );

    // Quick A -> B while Resync fires mid-flight must not cancel switch to B.
    state.update(&mut vcx, |s, cx| {
        s.open_project_folder(&proj_b.id, cx);
        s.handle_backend_event(BackendEvent::Resync, cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        state.read_with(&vcx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(proj_b.id.clone())
    );
    assert_eq!(
        rt.database().active_project_id().unwrap(),
        Some(proj_b.id.clone())
    );

    // Failed queued project write followed by a succeeding user write rolls back only the failed key.
    assert_eq!(
        state.read_with(&vcx, |s, _| s
            .editor_settings
            .get("editor.tabSize")
            .cloned()),
        Some(sage_workbench_store::EditorValue::Int(2))
    );
    state.update(&mut vcx, |s, cx| {
        s.active_project.as_mut().unwrap().id = "x".repeat(513);
        s.save_project_editor_setting("editor.tabSize", Some(&serde_json::json!(8)), cx);
        s.save_user_editor_setting("editor.wordWrap", serde_json::json!(false), cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        state.read_with(&vcx, |s, _| (
            s.editor_settings.get("editor.tabSize").cloned(),
            s.editor_settings.get("editor.wordWrap").cloned()
        )),
        (
            Some(sage_workbench_store::EditorValue::Int(2)),
            Some(sage_workbench_store::EditorValue::Bool(false))
        )
    );
    assert_eq!(
        rt.settings()
            .editor_settings()
            .unwrap()
            .get("editor.wordWrap"),
        Some(&sage_workbench_store::EditorValue::Bool(false))
    );
    state.update(&mut vcx, |s, _| {
        s.active_project.as_mut().unwrap().id = proj_b.id.clone();
    });

    // Pending non-default editor option write is flushed before checkpoint_and_close on exit.
    state.update(&mut vcx, |s, cx| {
        s.save_user_editor_setting("editor.tabSize", serde_json::json!(4), cx);
    });
    rt.shutdown_background_workers();
    let reopened =
        sage_workbench_store::SettingsStore::open(&base.join("profile/settings.db")).unwrap();
    assert_eq!(
        reopened.editor_settings().unwrap().get("editor.tabSize"),
        Some(&sage_workbench_store::EditorValue::Int(4))
    );
}
