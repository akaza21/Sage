use std::{collections::BTreeMap, fs, time::Duration};

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point,
    TestAppContext, VisualTestContext, point, px, size,
};
use sage_domain::{chat::WorkbenchWindowMode::Editor, resource::ResourceRef};
use sage_gpui::{
    editor::EditorCommand, runtime::BackendRuntime, shell::WorkbenchView, state::WorkbenchState,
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
}
