//! Black-box contracts for shell-chrome redesign:
//! 1. Surface resizable left sidebar (bounds 180..=360, default 240, SQLite persistence,
//!    drag resize/collapse/expand, double-click reset without single-click collapse,
//!    expanded Usage left strip with 5h/7d percentages at >=200px, and zero rail settings gears).
//! 2. Unified Settings takeover (Surface rail hidden, top `<- Back` button & Escape return
//!    directly to originating Editor file tab / Agent chat / Surface page; Editor opens Editor section).
//! 3. New thread (`Ctrl+N`) project inheritance from Agent/Editor, arrival highlight + focus
//!    (respecting Reduce Motion), Escape return when unmodified/empty, and narrow Now clearance.

use std::fs;

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use sage_domain::chat::{SURFACE_SIDEBAR_BOUNDS, WorkbenchWindowMode};
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{NEW_THREAD_KEY, SettingsSection, SurfacePage, WorkbenchState};
use sage_gpui_shell::shell;
use sage_test_support::TestTempDir;
use sage_workbench_store::SurfacePreferences;

mod editor_steps;
use editor_steps::{click, settle};

fn init_bench(
    cx: &mut TestAppContext,
    name: &str,
) -> (
    TestTempDir,
    BackendRuntime,
    Entity<WorkbenchState>,
    VisualTestContext,
    String,
    String,
    String,
) {
    cx.executor().allow_parking();
    let dir = TestTempDir::new(name);
    let alpha_dir = dir.join("alpha");
    let beta_dir = dir.join("beta");
    fs::create_dir_all(&alpha_dir).unwrap();
    fs::create_dir_all(&beta_dir).unwrap();
    fs::write(beta_dir.join("main.rs"), "fn main() {}\n").unwrap();
    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    let alpha_id = rt.create_project(&alpha_dir).unwrap().project.unwrap().id;
    let beta = rt.create_project(&beta_dir).unwrap().project.unwrap();
    let beta_id = beta.id.clone();
    let beta_root = beta.roots[0].id.clone();
    cx.update(|cx| {
        gpui_component::init(cx);
        shell::register_keybindings(cx);
    });
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Surface;
        s.surface_page = SurfacePage::Now;
        s.overlay = None;
        s
    });
    let shown = state.clone();
    let win = cx.add_window(move |w, cx| shell::WorkbenchView::new(shown, w, cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(&mut vcx);
    (dir, rt, state, vcx, alpha_id, beta_id, beta_root)
}

fn send_click(vcx: &mut VisualTestContext, pos: gpui::Point<gpui::Pixels>, click_count: usize) {
    vcx.simulate_event(MouseDownEvent {
        position: pos,
        button: MouseButton::Left,
        click_count,
        ..Default::default()
    });
    vcx.simulate_event(MouseUpEvent {
        position: pos,
        button: MouseButton::Left,
        click_count,
        ..Default::default()
    });
    settle(vcx);
}

fn drag_splitter(vcx: &mut VisualTestContext, start: gpui::Point<gpui::Pixels>, end_x: f32) {
    let step = if end_x < f32::from(start.x) {
        -10.0
    } else {
        10.0
    };
    let end = point(px(end_x), start.y);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    for at in [start + point(px(step), px(0.0)), end] {
        vcx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        settle(vcx);
    }
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
}

#[gpui::test]
fn surface_sidebar_resize_persistence_usage_strip_and_no_rail_settings_gears(
    cx: &mut TestAppContext,
) {
    let (dir, _rt, state, mut vcx, _, _, _) = init_bench(cx, "sage-surface-sidebar-redesign");

    // Default width is 240px with expanded Usage left strip & percentages visible, no rail settings gear.
    state.update(&mut vcx, |s, cx| {
        s.set_surface_prefs(
            SurfacePreferences {
                show_labels: true,
                usage_rings: true,
                ..s.surface_prefs
            },
            cx,
        );
    });
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.surface_sidebar_width),
        f32::from(SURFACE_SIDEBAR_BOUNDS.1)
    );
    assert!(vcx.debug_bounds("surface-rail").is_some());
    assert!(vcx.debug_bounds("surface-rail-usage-strip").is_some());
    assert!(vcx.debug_bounds("surface-rail-usage-numbers").is_some());
    assert!(vcx.debug_bounds("surface-rail-settings").is_none());

    // Below 200px (>= 180px): strip stays visible, percentages hide cleanly; at 200px percentages show.
    state.update(&mut vcx, |s, cx| s.set_surface_sidebar_width(190.0, cx));
    settle(&mut vcx);
    assert!(vcx.debug_bounds("surface-rail-usage-strip").is_some());
    assert!(vcx.debug_bounds("surface-rail-usage-numbers").is_none());

    state.update(&mut vcx, |s, cx| s.set_surface_sidebar_width(200.0, cx));
    settle(&mut vcx);
    assert!(vcx.debug_bounds("surface-rail-usage-numbers").is_some());

    // Single-click on splitter must NOT collapse; double-click resets width to 240px.
    state.update(&mut vcx, |s, cx| {
        s.set_surface_sidebar_width(312.0, cx);
        s.persist_layout();
    });
    settle(&mut vcx);
    let splitter_center = vcx
        .debug_bounds("splitter-surface-sidebar")
        .unwrap()
        .center();
    send_click(&mut vcx, splitter_center, 1);
    assert!(state.read_with(&vcx, |s, _| s.surface_prefs.show_labels));
    assert_eq!(state.read_with(&vcx, |s, _| s.surface_sidebar_width), 312.0);

    // Drag below 120px snaps collapsed (56px 3x1 usage stack); drag right expands again.
    let splitter_center = vcx
        .debug_bounds("splitter-surface-sidebar")
        .unwrap()
        .center();
    drag_splitter(&mut vcx, splitter_center, 80.0);
    assert!(!state.read_with(&vcx, |s, _| s.surface_prefs.show_labels));
    assert!(vcx.debug_bounds("surface-rail-usage-stack").is_some());

    let collapsed_splitter = vcx
        .debug_bounds("splitter-surface-sidebar")
        .unwrap()
        .center();
    drag_splitter(&mut vcx, collapsed_splitter, 296.0);
    assert!(state.read_with(&vcx, |s, _| s.surface_prefs.show_labels));
    let dragged_w = state.read_with(&vcx, |s, _| s.surface_sidebar_width);
    assert!((280.0..=310.0).contains(&dragged_w), "got {dragged_w}");

    // SQLite persistence round-trip across runtime reopen.
    state.read_with(&vcx, |s, _| s.flush_layout_persistence());
    let reopened = BackendRuntime::open_in(dir.join("profile")).unwrap();
    let saved = reopened.settings().workbench_layout().unwrap().unwrap();
    assert_eq!(saved.surface_sidebar_width, Some(f64::from(dragged_w)));

    // Double-click splitter resets width to default 240px.
    let splitter_center = vcx
        .debug_bounds("splitter-surface-sidebar")
        .unwrap()
        .center();
    send_click(&mut vcx, splitter_center, 1);
    send_click(&mut vcx, splitter_center, 2);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.surface_sidebar_width),
        f32::from(SURFACE_SIDEBAR_BOUNDS.1)
    );

    // Narrow 946x704 Surface Now renders cleanly without clipping the rail.
    vcx.simulate_resize(size(px(946.0), px(704.0)));
    settle(&mut vcx);
    let rail = vcx.debug_bounds("surface-rail").unwrap();
    assert!((f32::from(rail.size.width) - 240.0).abs() <= 1.0);

    // Editor Activity Bar has no bottom-left Settings gear.
    state.update(&mut vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    settle(&mut vcx);
    assert!(vcx.debug_bounds("editor-activity-bar").is_some());
    assert!(vcx.debug_bounds("editor-rail-settings").is_none());
}

#[gpui::test]
fn unified_settings_takeover_and_back_or_escape_returns_to_origin(cx: &mut TestAppContext) {
    let (_dir, _rt, state, mut vcx, _, beta_id, beta_root) =
        init_bench(cx, "sage-settings-takeover");

    // Open a real file tab in Editor mode, then invoke unified Settings.
    let file_ref = ResourceRef {
        root_id: beta_root,
        relative_path: "main.rs".into(),
    };
    state.update(&mut vcx, |s, cx| {
        s.open_file_tab_for_project(beta_id.clone(), file_ref, cx);
    });
    settle(&mut vcx);
    let editor_tab_id = state.read_with(&vcx, |s, _| s.active_editor_tab_id.clone());
    assert!(editor_tab_id.is_some());

    state.update(&mut vcx, |s, cx| s.open_unified_settings(cx));
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (
            s.window_mode,
            s.surface_page,
            s.requested_settings_section
        )),
        (
            WorkbenchWindowMode::Surface,
            SurfacePage::Settings,
            Some(SettingsSection::Editor)
        )
    );
    // Surface rail & splitter are completely hidden during Settings takeover; `<- Back` is shown.
    assert!(vcx.debug_bounds("surface-rail").is_none());
    assert!(vcx.debug_bounds("splitter-surface-sidebar").is_none());
    assert!(vcx.debug_bounds("settings-nav-back").is_some());

    // Clicking `<- Back` returns directly to the originating Editor file tab.
    click(&mut vcx, "settings-nav-back");
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.active_editor_tab_id.clone())),
        (WorkbenchWindowMode::Editor, editor_tab_id.clone())
    );

    // Re-open unified Settings from Editor and press Escape -> returns to the same Editor file tab.
    state.update(&mut vcx, |s, cx| s.open_unified_settings(cx));
    settle(&mut vcx);
    assert!(state.read_with(&vcx, |s, _| s.settings_page_open()));
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.active_editor_tab_id.clone())),
        (WorkbenchWindowMode::Editor, editor_tab_id)
    );
}

#[gpui::test]
fn new_thread_inherits_project_highlights_composer_and_escape_returns(cx: &mut TestAppContext) {
    let (_dir, rt, state, mut vcx, alpha_id, beta_id, beta_root) =
        init_bench(cx, "sage-new-thread-redesign");
    let beta_chat = rt.create_chat(&beta_id).unwrap();

    // Pre-select stale project `alpha` in New thread composer, then open a thread in `beta`.
    state.update(&mut vcx, |s, cx| {
        s.reload_bootstrap();
        s.choose_new_thread_project(Some(&alpha_id), cx);
        s.open_chat_in_agent(&beta_id, beta_chat.clone(), cx);
    });
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.window_mode),
        WorkbenchWindowMode::Agent
    );

    // Invoking New thread navigates to Surface -> Now, inherits `beta` (not stale `alpha`),
    // highlights the composer (also respecting Reduce Motion), and Escape returns to `beta_chat`.
    vcx.update(|_, cx| cx.set_reduce_motion(true));
    state.update(&mut vcx, |s, cx| s.create_new_chat(cx));
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (
            s.window_mode,
            s.surface_page,
            s.new_thread_project().map(|p| p.id.clone())
        )),
        (
            WorkbenchWindowMode::Surface,
            SurfacePage::Now,
            Some(beta_id.clone())
        )
    );
    assert!(vcx.debug_bounds("now-new-thread-highlight").is_some());

    // Pressing Escape while draft is unmodified/empty returns directly to Agent `beta_chat`.
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.active_chat_id.clone())),
        (WorkbenchWindowMode::Agent, Some(beta_chat))
    );

    // If the user types a draft after arriving via New thread, Escape must NOT leave Now.
    state.update(&mut vcx, |s, cx| s.create_new_chat(cx));
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| {
        s.composer_drafts
            .insert(NEW_THREAD_KEY.into(), "draft text".into());
        cx.notify();
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.surface_page)),
        (WorkbenchWindowMode::Surface, SurfacePage::Now)
    );

    // From Editor file tab in `beta`, New thread inherits `beta` and Escape returns to that tab.
    state.update(&mut vcx, |s, cx| {
        s.composer_drafts.remove(NEW_THREAD_KEY);
        s.open_file_tab_for_project(
            beta_id.clone(),
            ResourceRef {
                root_id: beta_root,
                relative_path: "main.rs".into(),
            },
            cx,
        );
    });
    settle(&mut vcx);
    let tab_id = state.read_with(&vcx, |s, _| s.active_editor_tab_id.clone());
    state.update(&mut vcx, |s, cx| s.create_new_chat(cx));
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| s.new_thread_project().map(|p| p.id.clone())),
        Some(beta_id)
    );
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.active_editor_tab_id.clone())),
        (WorkbenchWindowMode::Editor, tab_id)
    );
}
