use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_component::Root;
use sage_core::artifacts::{ArtifactKind, CreateAnnotationInput, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};
use sage_gpui_shell::shell::WorkbenchView;
use sage_resource_monitor::ResourceMonitor;

use crate::project_with_chat::ProjectWithChat;

pub(crate) fn save_artifact(saved: &ProjectWithChat, id: &str, kind: ArtifactKind, content: &str) {
    save_artifact_at(saved, id, kind, content, 1000);
}

pub(crate) fn save_artifact_at(
    saved: &ProjectWithChat,
    id: &str,
    kind: ArtifactKind,
    content: &str,
    now_ms: i64,
) {
    let artifact = CreateArtifactInput {
        id: id.into(),
        project_id: saved.project.id.clone(),
        chat_id: saved.chat.clone(),
        turn_id: None,
        title: id.into(),
        kind,
        language: None,
        summary: id.into(),
        content: content.into(),
        actionable: false,
        now_ms,
    };
    saved.runtime.upsert_chat_artifact(&artifact).expect("save");
}

pub(crate) fn save_note(
    saved: &ProjectWithChat,
    id: &str,
    artifact: &str,
    quote: &str,
    anchor: &str,
) {
    let note = CreateAnnotationInput {
        id: id.into(),
        project_id: saved.project.id.clone(),
        chat_id: saved.chat.clone(),
        artifact_id: artifact.into(),
        version: Some(1),
        quote: quote.into(),
        anchor: anchor.into(),
        anchor_kind: None,
        anchor_json: None,
        comment: format!("Comment {id}"),
        now_ms: 1001,
    };
    saved.runtime.add_artifact_annotation(&note).expect("note");
}

pub(crate) fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

pub(crate) fn shown(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.debug_bounds(selector).is_some()
}

pub(crate) fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector);
    let bounds = bounds.unwrap_or_else(|| panic!("{selector} is not shown"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    settle(vcx);
}

pub(crate) fn wait_for(
    vcx: &mut VisualTestContext,
    what: &str,
    mut ready: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready(vcx) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(80));
        settle(vcx);
    }
}

pub(crate) fn wait_until_chromium_is_gone(vcx: &mut VisualTestContext) {
    let monitor = ResourceMonitor::new();
    wait_for(vcx, "Chromium is gone", |_| {
        let mut processes = monitor.sample().processes.into_iter();
        !processes.any(|process| {
            process.pid != std::process::id() && !process.command.contains("--type=")
        })
    });
}

pub(crate) fn open_artifact(
    vcx: &mut VisualTestContext,
    state: &Entity<WorkbenchState>,
    artifact: &str,
) {
    let target = PendingArtifactFocus::Id(artifact.into());
    state.update(vcx, |state, cx| {
        state.open_artifact_in_right_pane(Some(target), cx);
    });
    settle(vcx);
}

pub(crate) fn open_artifacts_pane<'a>(
    cx: &'a mut TestAppContext,
    runtime: BackendRuntime,
    saved: &ProjectWithChat,
) -> (Entity<WorkbenchState>, &'a mut VisualTestContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut state = WorkbenchState::new(runtime);
        state.window_mode = WorkbenchWindowMode::Agent;
        state.active_project = Some(saved.project.clone());
        state.active_chat_id = Some(saved.chat.clone());
        state.sidebar_collapsed = true;
        state.right_pane_open = true;
        state.agent_right_pane_width = Some(576.);
        state.right_pane_lens = RightPaneLens::Artifacts;
        state.right_pane_tabs = vec![RightPaneLens::Artifacts, RightPaneLens::Changes];
        state
    });
    let shown_state = state.clone();
    let (_, vcx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| WorkbenchView::new(shown_state, window, cx));
        Root::new(view, window, cx)
    });
    let window = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(window, size(px(1280.), px(720.)));
    settle(vcx);
    (state, vcx)
}
