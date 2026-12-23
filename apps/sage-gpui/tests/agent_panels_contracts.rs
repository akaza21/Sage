//! PR-04b Agent panel contracts (owner decision 2026-12-18):
//! 1. Overview opens on launch from persisted `overview_default_open`, is non-modal (never an
//!    `overlay`), survives clicks/scroll outside its bounds, and closes only via `X` or toggle.
//! 2. `SubagentOpenTarget` (default `RightPane`) persists; subagents open as closable right-pane
//!    tabs beside an untouched center chat, or in the center stack when set to `Center`.

use gpui::{
    AppContext as _, IntoElement, Modifiers, ParentElement as _, ScrollDelta, ScrollEvent,
    Styled as _, TestAppContext, VisualTestContext, div, point, px,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    MAX_RIGHT_PANE_SUBAGENTS, RightPaneLens, SubagentTranscriptRequest, WorkbenchState,
};
use sage_workbench_store::{AgentPanelPreferences, SubagentOpenTarget};

struct Host(gpui::Entity<WorkbenchView>);

impl gpui::Render for Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().w(px(1280.0)).h(px(760.0)).child(self.0.clone())
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(b.center(), Modifiers::default());
    settle(vcx);
}

fn open_workbench(
    cx: &mut TestAppContext,
) -> (
    BackendRuntime,
    gpui::Entity<WorkbenchState>,
    String,
    &mut VisualTestContext,
) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-pr04b-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat = rt.create_chat(&proj.id).unwrap();
    let st_rt = rt.clone();
    let st_chat = chat.clone();
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(st_rt);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(proj);
        s.sidebar_collapsed = true;
        s.select_chat(st_chat, cx);
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    settle(vcx);
    (rt, state, chat, vcx)
}

#[gpui::test]
fn overview_is_persistent_non_modal_and_default_round_trips(cx: &mut TestAppContext) {
    let (rt, state, _chat, vcx) = open_workbench(cx);
    assert!(state.read_with(vcx, |s, _| s.overview_open && s.overlay.is_none()));
    let panel = vcx
        .debug_bounds("overview-panel")
        .expect("Overview open on launch");

    // Clicks and wheel scroll in the chat outside the panel must neither close nor be eaten by it.
    let pane = vcx.debug_bounds("chat-pane-primary").expect("chat pane");
    let outside = point(pane.origin.x + px(40.0), pane.center().y);
    assert!(
        !panel.contains(&outside),
        "probe point must lie outside the Overview panel"
    );
    vcx.simulate_click(outside, Modifiers::default());
    vcx.simulate_event(ScrollEvent {
        position: outside,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: Default::default(),
    });
    settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.overview_open && s.overlay.is_none()));
    assert!(vcx.debug_bounds("overview-panel").is_some());

    // Only the header X, the titlebar toggle, or Ctrl+Alt+O close/reopen it.
    click(vcx, "overview-close-btn");
    assert!(!state.read_with(vcx, |s, _| s.overview_open));
    assert!(vcx.debug_bounds("overview-panel").is_none());
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.overview_open));

    // `overview_default_open` + `subagent_open_target` persist in settings.db and seed startup.
    let saved = AgentPanelPreferences {
        overview_default_open: false,
        subagent_open_target: SubagentOpenTarget::Center,
    };
    state.update(vcx, |s, cx| s.set_agent_panel_prefs(saved, cx));
    assert_eq!(rt.settings().agent_panel_preferences().unwrap(), saved);
    let relaunched = vcx.new(|_| WorkbenchState::new(rt.clone()));
    relaunched.read_with(vcx, |s, _| {
        assert!(!s.overview_open);
        assert_eq!(s.agent_panel_prefs, saved);
    });
}

#[gpui::test]
fn overview_gives_its_space_to_the_right_pane(cx: &mut TestAppContext) {
    let (_rt, state, _chat, vcx) = open_workbench(cx);
    let shown = |vcx: &mut VisualTestContext| vcx.debug_bounds("overview-panel").is_some();
    assert!(shown(vcx));
    state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Changes, cx)
    });
    settle(vcx);
    assert!(!shown(vcx));
    state.update(vcx, |s, cx| s.set_right_pane(false, false, cx));
    settle(vcx);
    assert!(shown(vcx));
}

#[gpui::test]
fn subagent_target_routes_right_pane_tab_or_center_stack(cx: &mut TestAppContext) {
    let (_rt, state, chat, vcx) = open_workbench(cx);
    let req = |child: &str| SubagentTranscriptRequest {
        parent_chat_id: chat.clone(),
        item_id: format!("item-{child}"),
        child_thread_id: child.to_owned(),
        role_label: format!("Worker {child}"),
        identity: sage_ui_model::resolve_native_identity(None, None, None, &[]),
        ui_state: sage_ui_model::SubagentUiState::Completed,
        state_reason: None,
        stalled: false,
    };
    assert_eq!(
        state.read_with(vcx, |s, _| s.agent_panel_prefs.subagent_open_target),
        SubagentOpenTarget::RightPane
    );

    // Default RightPane: a closable tab mounts beside the untouched center chat.
    state.update(vcx, |s, cx| {
        s.open_subagent(req("a"), cx);
        s.open_subagent(req("a"), cx);
    });
    settle(vcx);
    let id = state.read_with(vcx, |s, _| {
        assert!(s.subagent_stack.is_empty() && s.right_pane_open);
        assert_eq!(s.active_chat_id.as_deref(), Some(chat.as_str()));
        assert_eq!(
            s.right_pane_subagents.tabs.len(),
            1,
            "re-open focuses, never duplicates"
        );
        let RightPaneLens::Subagent(id) = s.right_pane_lens else {
            panic!("expected Subagent lens, got {:?}", s.right_pane_lens)
        };
        id
    });
    assert!(vcx.debug_bounds("right-pane-subagent").is_some());
    assert!(vcx.debug_bounds("chat-pane-primary").is_some());

    // Closing the tab via its x drops the registry entry and the lens.
    click(
        vcx,
        Box::leak(format!("rp-tab-subagent-{id}-x").into_boxed_str()),
    );
    state.read_with(vcx, |s, _| {
        assert!(s.right_pane_subagents.tabs.is_empty());
        assert!(!s.right_pane_tabs.contains(&RightPaneLens::Subagent(id)));
    });
    assert!(vcx.debug_bounds("right-pane-subagent").is_none());

    // The registry stays bounded, evicting the oldest tab.
    state.update(vcx, |s, cx| {
        for n in 0..=MAX_RIGHT_PANE_SUBAGENTS {
            s.open_subagent(req(&format!("cap-{n}")), cx);
        }
        assert_eq!(s.right_pane_subagents.tabs.len(), MAX_RIGHT_PANE_SUBAGENTS);
        assert!(
            s.right_pane_subagents
                .tabs
                .iter()
                .all(|(_, v)| v.child_thread_id != "cap-0")
        );
    });

    // Switching the setting live routes the next click to the center breadcrumb stack.
    state.update(vcx, |s, cx| {
        let mut prefs = s.agent_panel_prefs;
        prefs.subagent_open_target = SubagentOpenTarget::Center;
        s.set_agent_panel_prefs(prefs, cx);
        s.overview_open = false;
        s.right_pane_open = false;
        s.open_subagent(req("center"), cx);
        assert_eq!(s.subagent_stack.len(), 1);
        assert!(
            s.right_pane_subagents
                .tabs
                .iter()
                .all(|(_, v)| v.child_thread_id != "center")
        );
    });
    settle(vcx);
    assert!(vcx.debug_bounds("subagent-heading").is_some());
    click(vcx, "subagent-message-parent");
    assert!(state.read_with(vcx, |s, _| s.subagent_stack.is_empty()));
    assert!(vcx.debug_bounds("subagent-heading").is_none());
}
