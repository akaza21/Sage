use std::collections::BTreeMap;

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, SurfacePage, WorkbenchState};
use sage_gpui_shell::shell::{WorkbenchView, load_shortcuts, register_keybindings};
use sage_test_support::TestTempDir;

const THEME: &str = "View: Toggle Dark/Light Theme";

fn start<'a>(
    runtime: &BackendRuntime,
    cx: &'a mut TestAppContext,
) -> (Entity<WorkbenchState>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        load_shortcuts(runtime.settings(), cx);
        register_keybindings(cx);
    });
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let shown = state.clone();
    let (_, cx) = cx.add_window_view(|window, cx| WorkbenchView::new(shown, window, cx));
    state.update(cx, |state, cx| {
        state.open_settings_section(SettingsSection::Shortcuts, cx);
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(4000.0)));
    (state, cx)
}

fn click(selector: String, times: usize, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds(selector.leak()).unwrap().center();
    cx.simulate_mouse_move(position, None, Modifiers::default());
    for click_count in 1..=times {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count,
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count,
            ..Default::default()
        });
    }
}

#[gpui::test]
fn a_changed_shortcut_counts_at_once_and_after_a_restart(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let folder = TestTempDir::new("sage-shortcuts");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let not_usable = BTreeMap::from([(
        "view-toggle-dark-light-theme".to_owned(),
        "ctrl-nothing-x a".to_owned(),
    )]);
    let settings = runtime.settings();
    settings.set_keyboard_shortcuts(&not_usable).unwrap();

    let (state, cx) = start(&runtime, cx);
    let toggles = |keys: &str, cx: &mut VisualTestContext| {
        let is_dark =
            |cx: &mut VisualTestContext| state.read_with(cx, |it, _| it.palette().is_dark);
        let before = is_dark(cx);
        cx.simulate_keystrokes(keys);
        before != is_dark(cx)
    };
    let sidebar = |cx: &mut VisualTestContext| state.read_with(cx, |it, _| it.sidebar_open());
    let warns = |cx: &mut VisualTestContext| cx.debug_bounds("record-shortcut-warning").is_some();
    let records = |cx: &mut VisualTestContext| cx.debug_bounds("record-shortcut").is_some();
    assert!(toggles("secondary-shift-l", cx));

    click(format!("shortcut-{THEME}"), 2, cx);
    for refused in ["a", "secondary-c", "secondary-v", "ctrl-shift-c", "tab"] {
        cx.simulate_keystrokes(refused);
        cx.simulate_keystrokes("enter");
        assert!(records(cx) && warns(cx), "{refused} was accepted");
    }
    cx.simulate_keystrokes("escape");
    assert!(!records(cx));
    assert!(toggles("secondary-shift-l", cx));

    click(format!("shortcut-change-{THEME}"), 2, cx);
    cx.simulate_keystrokes("secondary-b");
    assert!(records(cx) && warns(cx));
    cx.simulate_keystrokes("enter");
    assert!(!records(cx));
    let was_open = sidebar(cx);
    assert!(toggles("secondary-b", cx));
    assert_eq!(sidebar(cx), was_open);
    click("shortcut-search".into(), 1, cx);
    cx.simulate_keystrokes("[ backspace");
    assert_eq!(sidebar(cx), was_open, "[ was not typed");
    assert!(!toggles("secondary-shift-l", cx));

    cx.update(|_, cx| {
        cx.clear_key_bindings();
        load_shortcuts(runtime.settings(), cx);
        register_keybindings(cx);
    });
    assert!(toggles("secondary-b", cx));

    click(format!("shortcut-reset-{THEME}"), 1, cx);
    assert!(toggles("secondary-shift-l", cx) && !toggles("secondary-b", cx));
    let toggle_sidebar = "View: Toggle Primary Side Bar Visibility";
    click(format!("shortcut-reset-{toggle_sidebar}"), 1, cx);
    click(format!("shortcut-clear-{THEME}"), 2, cx);
    assert!(!records(cx));
    assert!(!toggles("secondary-shift-l", cx));
    let was_open = sidebar(cx);
    cx.simulate_keystrokes("secondary-b");
    assert_ne!(sidebar(cx), was_open);
}

#[gpui::test]
fn ctrl_n_follows_the_level_unless_you_gave_it_to_another_command(cx: &mut TestAppContext) {
    use WorkbenchWindowMode::{Editor, Surface};
    cx.background_executor.allow_parking();
    let folder = TestTempDir::new("sage-new-keys");
    let project = folder.join("project");
    std::fs::create_dir(&project).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let project = runtime.create_project(&project).unwrap().project.unwrap();
    let (state, cx) = start(&runtime, cx);
    state.update(cx, |it, cx| it.create_chat_in_project(&project.id, cx));
    let show = |level, cx: &mut VisualTestContext| {
        state.update(cx, |it, cx| it.set_window_mode(level, cx));
        cx.run_until_parked();
    };
    let level = |cx: &mut VisualTestContext| state.read_with(cx, |it, _| it.window_mode);
    let untitled = |cx: &mut VisualTestContext| state.read_with(cx, |it, _| it.editor_tabs.len());

    let place =
        |cx: &mut VisualTestContext| state.read_with(cx, |it, _| (it.window_mode, it.surface_page));

    show(Editor, cx);
    cx.simulate_keystrokes("secondary-n");
    assert_eq!((level(cx), untitled(cx)), (Editor, 1));
    cx.simulate_keystrokes("f1");
    cx.simulate_input("New Chat");
    cx.simulate_keystrokes("enter");
    assert_eq!(place(cx), (Surface, SurfacePage::Now));
    state.update(cx, |it, cx| it.open_surface_page(SurfacePage::Threads, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("secondary-n");
    assert_eq!(place(cx), (Surface, SurfacePage::Now));

    let chosen_before = BTreeMap::from([
        ("chat-new-chat".to_owned(), "secondary-alt-n".to_owned()),
        (
            "view-toggle-dark-light-theme".to_owned(),
            "secondary-n".to_owned(),
        ),
    ]);
    let settings = runtime.settings();
    settings.set_keyboard_shortcuts(&chosen_before).unwrap();
    cx.update(|_, cx| {
        cx.clear_key_bindings();
        load_shortcuts(runtime.settings(), cx);
        register_keybindings(cx);
    });
    state.update(cx, |it, cx| it.create_chat_in_project(&project.id, cx));
    show(Editor, cx);
    let is_dark = |cx: &mut VisualTestContext| state.read_with(cx, |it, _| it.palette().is_dark);
    let (was_dark, tabs) = (is_dark(cx), untitled(cx));
    cx.simulate_keystrokes("secondary-n");
    assert_ne!(is_dark(cx), was_dark);
    assert_eq!((level(cx), untitled(cx)), (Editor, tabs));
    cx.simulate_keystrokes("secondary-alt-n");
    assert_eq!(place(cx), (Surface, SurfacePage::Now));
}
