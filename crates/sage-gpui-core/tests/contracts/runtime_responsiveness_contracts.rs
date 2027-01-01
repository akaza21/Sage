use crate::chat_turns;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::project_with_chat::ProjectWithChat;
use gpui::{AppContext as _, Context, IntoElement, Render, TestAppContext, Window};
use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::contract::{
    ProjectionRevision, SafeText, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_runtime::{
    NotificationRecovery, NotificationSink, NotificationSinkFuture, ProjectionNotifier,
    PublishOutcome,
};
use sage_acp_store::{ItemContent, TextRole};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, coalesce_backend_events};
use sage_gpui_core::state::{WorkbenchState, extract_github_pr_urls};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{Status, status_mark};

#[derive(Default)]
struct RecordingSink(Mutex<Vec<NotificationRecovery>>);

impl NotificationSink for RecordingSink {
    fn observe_recovery_required(&self, reason: NotificationRecovery) {
        self.0.lock().unwrap().push(reason);
    }

    fn publish<'a>(&'a self, _event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn agents_know_the_active_project_right_after_a_restart() {
    let ProjectWithChat {
        runtime,
        project,
        folder,
        ..
    } = ProjectWithChat::new();
    assert_eq!(runtime.synced_acp_project_id().as_ref(), Some(&project.id));
    drop(runtime);
    let reopened = BackendRuntime::open_in(folder.join("profile")).unwrap();
    assert_eq!(reopened.synced_acp_project_id(), Some(project.id));
}

#[tokio::test]
async fn updates_of_two_projects_at_once_ask_for_a_full_refresh() {
    let sink = Arc::new(RecordingSink::default());
    let notifier = ProjectionNotifier::start_with(sink.clone(), tokio::spawn);
    for (project, outcome) in [
        ("project-a", PublishOutcome::Scheduled),
        ("project-b", PublishOutcome::BootstrapRequired),
    ] {
        let published = notifier.publish_committed(ProjectionChangedV1 {
            project_id: SageProjectId::parse(project).unwrap(),
            chat_id: SageChatId::parse("chat").unwrap(),
            session_id: SageAgentSessionId::parse("session").unwrap(),
            projection_revision: ProjectionRevision::new(1).unwrap(),
            child_projection_epoch: 0,
        });
        assert_eq!(published.unwrap(), outcome);
    }
    assert_eq!(
        *sink.0.lock().unwrap(),
        [NotificationRecovery::TupleContention]
    );
}

#[test]
fn a_burst_of_updates_keeps_one_per_chat_and_every_notice() {
    let changed = |chat: &str| BackendEvent::ProjectionChanged {
        project_id: "project".into(),
        chat_id: chat.into(),
    };
    let notice = BackendEvent::Toast {
        message: "kept".into(),
        is_error: false,
    };
    let burst = vec![
        changed("a"),
        changed("a"),
        notice,
        changed("b"),
        changed("a"),
    ];
    assert_eq!(coalesce_backend_events(burst).len(), 3);
}

#[test]
fn pull_requests_named_in_a_chat_are_found_once_and_newest_answer_first() {
    let ProjectWithChat {
        folder: _folder,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let page = runtime.load_chat_page(&project.id, &chat).unwrap();
    let turns = [
        (2, "https://github.com/octo/sage/pull/9"),
        (
            1,
            "https://github.com/octo/sage/pull/42/files, \
             https://github.com/octo/sage/pull/42#issuecomment-123, \
             (https://github.com/octo/sage/pull/42?w=1), \
             https://gitlab.com/octo/sage/pull/7 and https://github.com/octo/sage/pull/3.",
        ),
    ]
    .map(|(ordinal, text)| {
        let text = ItemContent::Text {
            role: TextRole::Assistant,
            text: SafeText::new("text", text).unwrap(),
            phase: None,
        };
        chat_turns::turn(&page, ordinal, TurnState::Completed, vec![(None, text)])
    });
    let loaded = chat_turns::loaded(page, turns.into());
    assert_eq!(
        extract_github_pr_urls(&loaded.page),
        [9, 42, 3].map(|number| format!("https://github.com/octo/sage/pull/{number}"))
    );
}

#[gpui::test]
fn the_chats_shown_side_by_side_and_the_last_chosen_one_are_kept(cx: &mut TestAppContext) {
    let created = ProjectWithChat::new();
    let runtime = &created.runtime;
    let [second, third] = [(); 2].map(|()| runtime.create_chat(&created.project.id).unwrap());
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat(created.chat.clone(), cx);
        s.open_chat_to_side(second.clone(), cx);
        s.select_chat(third.clone(), cx);
        s.reload_bootstrap();
        let shown = s.split_chats.as_ref().unwrap();
        let shown = [&shown.primary_chat_id, &shown.secondary_chat_id];
        assert!(
            shown.contains(&&second) && shown.contains(&&third),
            "{shown:?}"
        );
        s.select_chat(created.chat.clone(), cx);
        s.select_chat(second.clone(), cx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.bootstrap().unwrap().active_tab_id.as_ref() != Some(&second) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn a_refresh_notice_ends_with_the_refresh_and_shows_its_failure(cx: &mut TestAppContext) {
    let created = ProjectWithChat::new();
    let state = cx.new(|_| WorkbenchState::new(created.runtime.clone()));
    state.update(cx, |s, cx| {
        let running = |s: &WorkbenchState| s.toasts.iter().filter(|t| t.in_progress).count();
        s.start_harness_refresh_with_toast("Refreshing", cx);
        s.start_harness_refresh_with_toast("Refreshing", cx);
        s.handle_backend_event(BackendEvent::HarnessesUpdated, cx);
        assert_eq!(running(s), 1);
        s.handle_backend_event(BackendEvent::HarnessRefreshFinished { error: None }, cx);
        assert_eq!(running(s), 0);

        s.recheck_harnesses(cx);
        assert!(s.is_rechecking_harnesses() && running(s) == 1);
        let failed = BackendEvent::HarnessRefreshFinished {
            error: Some("check failed".into()),
        };
        s.handle_backend_event(failed, cx);
        assert!(!s.is_rechecking_harnesses() && running(s) == 0);

        s.start_quota_refresh_with_toast(cx);
        assert_eq!(running(s), 1);
        let failed = BackendEvent::QuotaProbeFinished {
            summary: None,
            error: Some("probe failed".into()),
        };
        s.handle_backend_event(failed, cx);
        assert_eq!(running(s), 0);
        let mut notices = s.toasts.iter();
        assert!(notices.any(|t| t.is_error && t.message == "probe failed"));
    });
}

struct RunningMark {
    draws: usize,
}

impl Render for RunningMark {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        status_mark(Status::Running, &SagePalette::dark())
    }
}

#[gpui::test]
fn a_running_mark_turns_without_drawing_its_page_again(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (view, vcx) = cx.add_window_view(|_, _| RunningMark { draws: 0 });
    vcx.run_until_parked();
    let draws = view.read_with(vcx, |mark, _| mark.draws);
    for _ in 0..10 {
        vcx.executor().advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
    }
    assert_eq!(view.read_with(vcx, |mark, _| mark.draws), draws);
}
