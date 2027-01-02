use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::browser::BrowserPane;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{active_ui_zoom_pct, sync_appearance_tokens, ui_px};
use sage_gpui_shell::shell::{
    ResetZoom, WorkbenchView, ZoomIn, ZoomOut, load_shortcuts, register_keybindings,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT, UiAppearance};

const THEME: &str = "View: Toggle Dark/Light Theme";
static SERIAL: Mutex<()> = Mutex::new(());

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
    cx.simulate_resize(size(px(1440.0), px(4000.0)));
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
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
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
    use WorkbenchWindowMode::{Agent, Editor, Surface};
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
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

    show(Editor, cx);
    cx.simulate_keystrokes("secondary-n");
    assert_eq!((level(cx), untitled(cx)), (Editor, 1));
    cx.simulate_keystrokes("f1");
    cx.simulate_input("New Chat");
    cx.simulate_keystrokes("enter");
    assert_eq!(level(cx), Agent);
    show(Surface, cx);
    cx.simulate_keystrokes("secondary-n");
    assert_eq!(level(cx), Agent);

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
    assert_eq!(level(cx), Agent);
}

struct BrowserZoomHost {
    pane: Entity<BrowserPane>,
    workbench_zooms: usize,
}

impl Render for BrowserZoomHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context("Workbench")
            .on_action(cx.listener(|this, _: &ZoomIn, _, _| this.workbench_zooms += 1))
            .on_action(cx.listener(|this, _: &ZoomOut, _, _| this.workbench_zooms += 1))
            .on_action(cx.listener(|this, _: &ResetZoom, _, _| this.workbench_zooms += 1))
            .child(self.pane.clone())
    }
}

#[gpui::test]
fn global_app_zoom_scales_window_rem_size_persists_and_yields_to_browser_preview(
    cx: &mut TestAppContext,
) {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    cx.background_executor.allow_parking();
    let folder = TestTempDir::new("sage-global-zoom");
    let profile = folder.join("profile");
    let runtime = BackendRuntime::open_in(profile.clone()).unwrap();
    let approx = |got: gpui::Pixels, want: f32| (f32::from(got) - want).abs() < 0.01;
    let check = |pct: u16, vcx: &mut VisualTestContext, rt: &BackendRuntime| {
        vcx.run_until_parked();
        let want = 14.0 * f32::from(pct) / 100.0;
        assert_eq!(active_ui_zoom_pct(), pct);
        assert!(approx(vcx.update(|w, _| w.rem_size()), want), "{pct}%");
        assert!(approx(ui_px(14.0), want), "{pct}% ui_px");
        assert_eq!(rt.settings().ui_appearance().unwrap().zoom_pct, pct);
        assert!(vcx.debug_bounds("ui-zoom-value").is_some());
        assert!(
            vcx.debug_bounds(format!("ui-zoom-value-{pct}").leak())
                .is_some()
        );
        assert_eq!(
            vcx.debug_bounds("ui-zoom-reset").is_some(),
            pct != DEFAULT_UI_ZOOM_PCT
        );
    };
    {
        let (state, vcx) = start(&runtime, cx);
        state.update(vcx, |s, cx| {
            s.open_settings_section(SettingsSection::Appearance, cx)
        });
        check(DEFAULT_UI_ZOOM_PCT, vcx, &runtime);
        for (chord, times, want) in [
            ("secondary-=", 1, 110),
            ("secondary-+", 1, 120),
            ("secondary--", 1, 110),
            ("secondary-=", 6, MAX_UI_ZOOM_PCT),
            ("secondary--", 10, MIN_UI_ZOOM_PCT),
            ("secondary-0", 1, DEFAULT_UI_ZOOM_PCT),
        ] {
            for _ in 0..times {
                vcx.simulate_keystrokes(chord);
            }
            check(want, vcx, &runtime);
        }
        click("ui-zoom-in".into(), 1, vcx);
        vcx.run_until_parked();
        click("ui-zoom-in".into(), 1, vcx);
        check(120, vcx, &runtime);
        vcx.update(|w, _| w.remove_window());
        vcx.run_until_parked();
    }
    drop(runtime);
    sync_appearance_tokens(&UiAppearance::default());
    let reopened = BackendRuntime::open_in(profile).unwrap();
    let state = cx.new(|_| WorkbenchState::new(reopened.clone()));
    assert_eq!(active_ui_zoom_pct(), 120);
    let shown = state.clone();
    {
        let (_, vcx) = cx.add_window_view(|w, cx| WorkbenchView::new(shown, w, cx));
        vcx.simulate_resize(size(px(1440.0), px(4000.0)));
        state.update(vcx, |s, cx| {
            s.open_settings_section(SettingsSection::Appearance, cx)
        });
        check(120, vcx, &reopened);
        state.update(vcx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            s.open_new_browser_tab(None, cx);
        });
        vcx.run_until_parked();
        click("browser-ntp-search".into(), 1, vcx);
        for chord in ["secondary-=", "secondary-+", "secondary--", "secondary-0"] {
            vcx.simulate_keystrokes(chord);
            assert_eq!(active_ui_zoom_pct(), 120, "{chord}");
            assert!(approx(vcx.update(|w, _| w.rem_size()), 14.0 * 1.2));
        }
        state.update(vcx, |s, cx| {
            s.open_settings_section(SettingsSection::Appearance, cx)
        });
        vcx.run_until_parked();
        click("ui-zoom-reset".into(), 1, vcx);
        check(DEFAULT_UI_ZOOM_PCT, vcx, &reopened);
        vcx.update(|w, _| w.remove_window());
        vcx.run_until_parked();
    }
    let tab = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let host_state = state.clone();
    let (host, vcx) = cx.add_window_view(|w, cx| BrowserZoomHost {
        pane: cx.new(|cx| BrowserPane::new_for_tab(host_state, tab, w, cx)),
        workbench_zooms: 0,
    });
    vcx.simulate_resize(size(px(1000.0), px(700.0)));
    vcx.run_until_parked();
    let pane = host.read_with(vcx, |h, _| h.pane.clone());
    let rem_before = vcx.update(|w, _| w.rem_size());
    click("browser-ntp-search".into(), 1, vcx);
    vcx.simulate_keystrokes("secondary-=");
    let vp_125 = pane
        .read_with(vcx, |p, _| p.synced_desktop_viewport())
        .unwrap();
    vcx.simulate_keystrokes("secondary-0");
    let vp_100 = pane
        .read_with(vcx, |p, _| p.synced_desktop_viewport())
        .unwrap();
    assert_eq!(vp_125.0, (f64::from(vp_100.0) / 1.25).round() as u32);
    assert_eq!(vp_125.1, (f64::from(vp_100.1) / 1.25).round() as u32);
    assert_eq!(host.read_with(vcx, |h, _| h.workbench_zooms), 0);
    assert_eq!(active_ui_zoom_pct(), DEFAULT_UI_ZOOM_PCT);
    assert_eq!(vcx.update(|w, _| w.rem_size()), rem_before);
}
