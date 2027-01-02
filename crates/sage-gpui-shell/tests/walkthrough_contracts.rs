use std::{fs, sync::Mutex};

use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, SpringPlayback, TestAppContext, VisualTestContext,
    point, px, size,
};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor, Surface};
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{ActiveOverlay, SurfacePage, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::apply_reduced_motion;
use sage_gpui_core::walkthrough::{
    ActiveWalkthrough, ContextualTip, StartQuickTour, WALKTHROUGH_CARD_WIDTH_PX,
    WALKTHROUGH_TOUR_CARD_HEIGHT_PX, WalkthroughAnchor, WalkthroughPalette, WalkthroughStop,
    compute_walkthrough_placement, dispatch_start_quick_tour, set_walkthrough_anchor_bounds,
    walkthrough_spring_playback,
};
use sage_gpui_shell::shell::{self, WorkbenchView};

static SERIAL: Mutex<()> = Mutex::new(());

fn init_runtime(
    cx: &mut TestAppContext,
    name: &str,
) -> (sage_test_support::TestTempDir, BackendRuntime) {
    cx.executor().allow_parking();
    let dir = sage_test_support::TestTempDir::new(name);
    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    cx.update(|cx| {
        gpui_component::init(cx);
        shell::load_shortcuts(rt.settings(), cx);
        shell::register_keybindings(cx);
    });
    (dir, rt)
}

fn open_shell(
    cx: &mut TestAppContext,
    rt: &BackendRuntime,
    setup: impl FnOnce(&mut WorkbenchState),
) -> (
    Entity<WorkbenchState>,
    Entity<WorkbenchView>,
    VisualTestContext,
) {
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        setup(&mut s);
        s
    });
    let st = state.clone();
    let win = cx.add_window(move |w, cx| WorkbenchView::new(st, w, cx));
    let view = win.entity(cx).unwrap();
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle(&mut vcx);
    (state, view, vcx)
}

fn settle(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
}

fn click_id(vcx: &mut VisualTestContext, id: &'static str) {
    let bounds = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("expected rendered element `{id}`"));
    vcx.simulate_click(bounds.center(), Modifiers::default());
    settle(vcx);
}

#[gpui::test]
fn tour_auto_launches_after_onboarding_supports_keyboard_skip_and_replay(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, rt) = init_runtime(cx, "walkthrough-tour");
    let (state, view, mut vcx) = open_shell(cx, &rt, |s| {
        s.overlay = Some(ActiveOverlay::Onboarding);
    });

    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
    state.update(&mut vcx, |s, cx| s.complete_onboarding(cx));
    settle(&mut vcx);

    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::LevelSwitch))
    );
    assert!(vcx.debug_bounds("walkthrough-card").is_some());
    assert!(vcx.debug_bounds("walkthrough-scrim").is_some());

    // Keyboard navigation: ArrowRight -> step 2, ArrowLeft -> step 1, Enter on Next -> 2 -> 3 -> Done.
    vcx.simulate_keystrokes("right");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::NewThread))
    );
    vcx.simulate_keystrokes("left");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::LevelSwitch))
    );

    // Tab cycles across card controls (Next -> Skip -> Next on step 1) and Enter activates Next.
    vcx.simulate_keystrokes("tab tab enter");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::NewThread))
    );
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::Settings))
    );
    // Done completes and persists walkthrough_completed = true.
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
    assert!(rt.settings().walkthrough_completed().unwrap());

    // Fresh user who completed onboarding in this release must NOT get the existing-user migration tip.
    state.update(&mut vcx, |s, cx| s.set_window_mode(Agent, cx));
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);

    // Replaying via StartQuickTour from Settings/Editor returns to Surface -> Now and opens Step 1.
    state.update(&mut vcx, |s, cx| {
        s.set_window_mode(Editor, cx);
        s.open_surface_page(SurfacePage::Settings, cx);
    });
    settle(&mut vcx);
    vcx.update(dispatch_start_quick_tour);
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::LevelSwitch))
    );
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.surface_page)),
        (Surface, SurfacePage::Now)
    );

    // Escape dismisses and preserves completion.
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);

    // Replay via StartQuickTour action + Skip button click.
    vcx.dispatch_action(StartQuickTour);
    settle(&mut vcx);
    click_id(&mut vcx, "walkthrough-skip");
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);

    // Re-running onboarding after walkthrough_completed=true does not auto-launch tour again.
    state.update(&mut vcx, |s, cx| s.open_onboarding(cx));
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| s.complete_onboarding(cx));
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
}

#[gpui::test]
fn contextual_one_time_tips_show_once_non_blocking_and_persist_dismissal(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, rt) = init_runtime(cx, "walkthrough-tips");
    rt.settings().set_onboarding_completed(true).unwrap();

    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("lib.rs"), "pub fn old() {}\n").unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    assert!(
        sage_gpui_core::shell_shared::command_list::all_commands()
            .any(|cmd| cmd.label == "Start Quick Tour"),
        "Command Palette must expose Start Quick Tour"
    );

    let (state, view, mut vcx) = open_shell(cx, &rt, |s| {
        s.window_mode = Surface;
    });
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);

    // Existing onboarded user visiting Agent sees ChangesMovedToEditor once (non-blocking, no scrim)
    // WITHOUT stealing keyboard focus or swallowing Space/Enter while typing.
    state.update(&mut vcx, |s, cx| s.set_window_mode(Agent, cx));
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tip(ContextualTip::ChangesMovedToEditor))
    );
    assert!(vcx.debug_bounds("walkthrough-card").is_some());
    assert!(vcx.debug_bounds("walkthrough-scrim").is_none());
    vcx.simulate_keystrokes("space");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tip(ContextualTip::ChangesMovedToEditor)),
        "non-modal contextual tip must not steal focus or dismiss on Space"
    );

    click_id(&mut vcx, "walkthrough-tip-dismiss");
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
    assert!(
        rt.settings()
            .is_walkthrough_tip_dismissed(ContextualTip::ChangesMovedToEditor.id())
            .unwrap()
    );

    // Revisiting Agent must never re-show the dismissed migration tip.
    state.update(&mut vcx, |s, cx| s.set_window_mode(Surface, cx));
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| s.set_window_mode(Agent, cx));
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);

    // Opening a diff in Editor triggers FirstDiffReview once without stealing focus; clicking dismiss persists.
    let root_id = project.roots[0].id.clone();
    state.update(&mut vcx, |s, cx| {
        s.open_project_folder(&project.id, cx);
        s.open_diff_tab(
            ResourceRef {
                root_id,
                relative_path: "lib.rs".into(),
            },
            cx,
        );
    });
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tip(ContextualTip::FirstDiffReview))
    );
    assert!(vcx.debug_bounds("walkthrough-scrim").is_none());
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tip(ContextualTip::FirstDiffReview)),
        "FirstDiffReview tip must not hijack Enter while user is in Editor"
    );

    click_id(&mut vcx, "walkthrough-tip-dismiss");
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
    assert!(
        rt.settings()
            .is_walkthrough_tip_dismissed(ContextualTip::FirstDiffReview.id())
            .unwrap()
    );

    // Re-entering Editor diff never re-shows FirstDiffReview.
    state.update(&mut vcx, |s, cx| s.set_window_mode(Surface, cx));
    settle(&mut vcx);
    state.update(&mut vcx, |s, cx| s.set_window_mode(Editor, cx));
    settle(&mut vcx);
    assert_eq!(view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)), None);
}

#[gpui::test]
fn anchor_clamping_light_dark_theme_tokens_and_reduce_motion(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let viewports = [(1440.0, 900.0), (860.0, 640.0), (480.0, 540.0)];
    let reported_cases = [
        None,
        Some(Bounds::new(
            point(px(-400.0), px(-400.0)),
            size(px(40.0), px(20.0)),
        )),
        Some(Bounds::new(
            point(px(24.0), px(8.0)),
            size(px(180.0), px(28.0)),
        )),
        Some(Bounds::new(
            point(px(440.0), px(490.0)),
            size(px(36.0), px(30.0)),
        )),
    ];

    for anchor in WalkthroughAnchor::ALL {
        for &(vw, vh) in &viewports {
            for &reported in &reported_cases {
                let p = compute_walkthrough_placement(
                    anchor,
                    reported,
                    (vw, vh),
                    (WALKTHROUGH_CARD_WIDTH_PX, WALKTHROUGH_TOUR_CARD_HEIGHT_PX),
                );
                assert!(p.card.left >= 12.0 && p.card.right() <= vw - 12.0 + 0.1);
                assert!(p.card.top >= 12.0 && p.card.bottom() <= vh - 12.0 + 0.1);
                assert!(p.spotlight.left >= 0.0 && p.spotlight.right() <= vw + 0.1);
                assert!(p.spotlight.top >= 0.0 && p.spotlight.bottom() <= vh + 0.1);
            }
        }
    }

    // Light & Dark palettes derive strictly from SagePalette without hardcoded dark card colors.
    let dark = WalkthroughPalette::from_sage(&SagePalette::dark());
    let light = WalkthroughPalette::from_sage(&SagePalette::light());
    assert!(dark.is_dark && !light.is_dark);
    assert_ne!(dark.card_bg, light.card_bg);
    assert!(light.card_bg.l > 0.9 && dark.card_bg.l < 0.2);
    assert!(light.title_fg.l < 0.2 && dark.title_fg.l > 0.8);
    assert_eq!(light.ring, SagePalette::light().accent);
    assert_eq!(dark.ring, SagePalette::dark().accent);

    // Reduce Motion snaps springs instantaneously; normal motion runs SETTLE spring.
    assert_eq!(walkthrough_spring_playback(true), SpringPlayback::Completed);
    assert_eq!(walkthrough_spring_playback(false), SpringPlayback::Running);
    cx.update(|cx| {
        apply_reduced_motion(true, cx);
        assert!(cx.reduce_motion());
        set_walkthrough_anchor_bounds(
            WalkthroughAnchor::LevelSwitch,
            Some(Bounds::new(
                point(px(60.0), px(6.0)),
                size(px(200.0), px(28.0)),
            )),
            cx,
        );
        apply_reduced_motion(false, cx);
    });
}

#[gpui::test]
fn integrated_anchors_and_settings_replay_quick_tour_work_end_to_end(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, rt) = init_runtime(cx, "walkthrough-integrated");
    rt.settings().set_onboarding_completed(true).unwrap();
    rt.settings().set_walkthrough_completed(true).unwrap();
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("main.rs"), "fn main() {}\n").unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&project.id).unwrap();

    let (state, view, mut vcx) = open_shell(cx, &rt, |s| {
        s.window_mode = Surface;
        s.surface_page = SurfacePage::Now;
    });

    // Surface -> Now paints NewThread anchor bounds.
    let now_bounds = vcx.read(|cx| {
        sage_gpui_core::walkthrough::walkthrough_anchor_bounds(WalkthroughAnchor::NewThread, cx)
    });
    assert!(
        now_bounds.is_some_and(|b| f32::from(b.size.width) > 100.0),
        "NewThread anchor must report live painted bounds on Surface -> Now"
    );

    // Agent Overview paints AgentOverviewChanges anchor bounds.
    state.update(&mut vcx, |s, cx| {
        s.open_chat_in_agent(&project.id, chat_id.clone(), cx);
        s.set_overview_open(true, cx);
    });
    settle(&mut vcx);
    let changes_bounds = vcx.read(|cx| {
        sage_gpui_core::walkthrough::walkthrough_anchor_bounds(
            WalkthroughAnchor::AgentOverviewChanges,
            cx,
        )
    });
    assert!(
        changes_bounds.is_some_and(|b| f32::from(b.size.width) > 40.0),
        "AgentOverviewChanges anchor must report live painted bounds in Agent Overview"
    );

    // Editor review paints EditorReviewCompanion anchor bounds.
    let root_id = project.roots[0].id.clone();
    state.update(&mut vcx, |s, cx| {
        s.enter_editor_review_for_file_in_chat_with_width(
            Some(chat_id),
            None,
            ResourceRef {
                root_id,
                relative_path: "main.rs".into(),
            },
            Some(1280.0),
            cx,
        );
    });
    settle(&mut vcx);
    let review_bounds = vcx.read(|cx| {
        sage_gpui_core::walkthrough::walkthrough_anchor_bounds(
            WalkthroughAnchor::EditorReviewCompanion,
            cx,
        )
    });
    assert!(
        review_bounds.is_some_and(|b| f32::from(b.size.width) > 40.0),
        "EditorReviewCompanion anchor must report live painted bounds during Editor review"
    );

    // Clicking Settings -> Surface -> Replay Quick Tour triggers StartQuickTour end-to-end.
    state.update(&mut vcx, |s, cx| {
        s.open_settings_section(sage_gpui_core::state::SettingsSection::Surface, cx);
    });
    settle(&mut vcx);
    click_id(&mut vcx, "settings-replay-quick-tour");
    assert_eq!(
        view.read_with(&vcx, |v, cx| v.active_walkthrough(cx)),
        Some(ActiveWalkthrough::Tour(WalkthroughStop::LevelSwitch))
    );
    assert_eq!(
        state.read_with(&vcx, |s, _| (s.window_mode, s.surface_page)),
        (Surface, SurfacePage::Now)
    );
}
