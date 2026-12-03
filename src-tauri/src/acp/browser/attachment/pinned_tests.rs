use super::*;
use crate::acp::browser::{
    BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest, BrowserResult,
    permission::{
        BrowserCapabilityDispatch, BrowserDispatchPermit, BrowserPermissionChoice,
        BrowserPermissionGate, BrowserPermissionPrompt, PendingBrowserResult,
    },
};

struct SnapshotPort {
    text: String,
    on_dispatch: Option<Box<dyn FnMut() + Send>>,
}

impl BrowserCapabilityDispatch for SnapshotPort {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        let BrowserCommand::SnapshotPage {} = request.command else {
            return Err(BrowserFailure::InvalidRequest);
        };
        permit.with_live_lock(|| {
            permit.mark_issued();
            Ok(())
        })?;
        if let Some(hook) = self.on_dispatch.as_mut() {
            hook();
        }
        let text = self.text.clone();
        Ok(Box::new(move || {
            Ok(BrowserResult::SnapshotPage {
                navigation_epoch: 1,
                text,
                nodes: Vec::new(),
            })
        }))
    }
}

struct ScopedPinnedGuard<'a> {
    registry: &'a BrowserAttachments,
    tab_number: u64,
    lease: AttachmentLease,
}

impl Drop for ScopedPinnedGuard<'_> {
    fn drop(&mut self) {
        self.registry
            .detach_pinned_agent(self.tab_number, &self.lease);
    }
}

fn run_pinned_snapshot(
    registry: &BrowserAttachments,
    project: &SageProjectId,
    chat: &SageChatId,
    session: &str,
    tab_label: &str,
    on_dispatch: Option<Box<dyn FnMut() + Send>>,
) -> Result<BrowserResult, BrowserFailure> {
    let tab_number = tab_label
        .strip_prefix("browser-")
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or(BrowserFailure::Unavailable)?;
    let lease = registry.attach_pinned_agent(
        project.clone(),
        chat.clone(),
        session,
        tab_label,
        "https://claude.ai/chat/doc-1",
        1,
    )?;
    let _guard = ScopedPinnedGuard {
        registry,
        tab_number,
        lease: lease.clone(),
    };
    let scope = BrowserScope {
        session_id: session.to_owned(),
        tab_id: tab_number,
    };
    let authority = lease
        .authority_for(&scope)
        .ok_or(if lease.user_controls() {
            BrowserFailure::UserControl
        } else {
            BrowserFailure::Denied
        })?;
    let mut gate = BrowserPermissionGate::new(
        SnapshotPort {
            text: "Claude doc body".into(),
            on_dispatch,
        },
        |_: &BrowserPermissionPrompt| BrowserPermissionChoice::AllowOnce,
        authority,
    );
    gate.perform(&BrowserRequest {
        scope,
        command: BrowserCommand::SnapshotPage {},
    })
}

#[test]
fn pinned_app_sequential_repeat_calls_in_same_session_all_succeed() {
    let registry = BrowserAttachments::default();
    let project = SageProjectId::parse("project-one").unwrap();
    let chat = SageChatId::parse("chat-one").unwrap();

    for call in 1..=3 {
        let result =
            run_pinned_snapshot(&registry, &project, &chat, "session-1", "browser-5", None);
        assert!(
            matches!(
                result,
                Ok(BrowserResult::SnapshotPage { ref text, .. }) if text == "Claude doc body"
            ),
            "call {call} should succeed without lease collision, got {result:?}"
        );
        // Scoped lease is detached on drop; no stale control state remains.
        assert_eq!(registry.agent_control("browser-5"), None);
    }
}

#[test]
fn pinned_app_cross_chat_sequential_calls_both_succeed() {
    let registry = BrowserAttachments::default();
    let project = SageProjectId::parse("project-one").unwrap();
    let chat_a = SageChatId::parse("chat-a").unwrap();
    let chat_b = SageChatId::parse("chat-b").unwrap();

    let first = run_pinned_snapshot(&registry, &project, &chat_a, "session-a", "browser-5", None);
    assert!(matches!(first, Ok(BrowserResult::SnapshotPage { .. })));

    let second = run_pinned_snapshot(&registry, &project, &chat_b, "session-b", "browser-5", None);
    assert!(
        matches!(second, Ok(BrowserResult::SnapshotPage { .. })),
        "second chat must not hit Unauthorized/Denied lease collision: {second:?}"
    );
}

#[test]
fn pinned_app_succeeds_when_chat_is_at_max_agent_tabs_and_never_joins_sweep_list() {
    let registry = BrowserAttachments::default();
    let project = SageProjectId::parse("project-one").unwrap();
    let chat = SageChatId::parse("chat-one").unwrap();

    for number in 10..(10 + MAX_AGENT_TABS_PER_SESSION as u64) {
        registry
            .attach_agent(
                project.clone(),
                chat.clone(),
                "session-1",
                &format!("browser-{number}"),
                "https://example.com/",
                1,
            )
            .unwrap();
    }
    assert_eq!(
        registry.agent_count(&project, &chat, "session-1"),
        MAX_AGENT_TABS_PER_SESSION
    );

    let lease = registry
        .attach_pinned_agent(
            project.clone(),
            chat.clone(),
            "session-1",
            "browser-5",
            "https://claude.ai/chat/doc-1",
            1,
        )
        .expect("pinned app must not be blocked by MAX_AGENT_TABS_PER_SESSION");
    // While live, the pinned app must not count as a chat openTab or appear in
    // chat sweep lists that close agent-opened tabs when a chat ends.
    assert_eq!(
        registry.agent_count(&project, &chat, "session-1"),
        MAX_AGENT_TABS_PER_SESSION
    );
    assert!(
        !registry
            .agent_labels_for_chat(&project, &chat)
            .contains(&"browser-5".to_owned())
    );
    assert_ne!(
        registry
            .agent_latest(&project, &chat, "session-1")
            .map(|l| l.tab_number),
        Some(5)
    );
    registry.detach_pinned_agent(5, &lease);
    assert_eq!(
        registry.agent_count(&project, &chat, "session-1"),
        MAX_AGENT_TABS_PER_SESSION
    );
}

#[test]
fn pinned_app_user_takeover_persists_across_lease_drop_until_hand_back() {
    let registry = Arc::new(BrowserAttachments::default());
    let project = SageProjectId::parse("project-one").unwrap();
    let chat_a = SageChatId::parse("chat-a").unwrap();
    let chat_b = SageChatId::parse("chat-b").unwrap();

    // Take over mid-call while Chat A holds the scoped pinned-app lease.
    let takeover_registry = Arc::clone(&registry);
    let mid_call = run_pinned_snapshot(
        &registry,
        &project,
        &chat_a,
        "session-a",
        "browser-5",
        Some(Box::new(move || {
            assert!(takeover_registry.take_over("browser-5"));
        })),
    );
    assert_eq!(mid_call, Err(BrowserFailure::OutcomeUnknown));

    // After the scoped lease drops, takeover MUST still be active for chrome and calls.
    assert!(registry.tab_under_user_control("browser-5"));
    assert_eq!(
        registry.agent_control("browser-5"),
        Some(AgentControl {
            project_id: project.clone(),
            chat_id: chat_a.clone(),
            user_control: true,
            developer_mode: false,
        })
    );
    assert_eq!(
        run_pinned_snapshot(&registry, &project, &chat_a, "session-a", "browser-5", None),
        Err(BrowserFailure::UserControl)
    );
    assert_eq!(
        run_pinned_snapshot(&registry, &project, &chat_b, "session-b", "browser-5", None),
        Err(BrowserFailure::UserControl)
    );

    // Handing back clears the persistent takeover and lets subsequent calls succeed.
    assert!(registry.hand_back("browser-5"));
    assert!(!registry.tab_under_user_control("browser-5"));
    assert_eq!(registry.agent_control("browser-5"), None);
    assert!(matches!(
        run_pinned_snapshot(&registry, &project, &chat_b, "session-b", "browser-5", None),
        Ok(BrowserResult::SnapshotPage { .. })
    ));
}

#[test]
fn pinned_app_respects_user_takeover_from_an_attached_chat_tab() {
    let registry = BrowserAttachments::default();
    let project = SageProjectId::parse("project-one").unwrap();
    let chat_a = SageChatId::parse("chat-a").unwrap();
    let chat_b = SageChatId::parse("chat-b").unwrap();

    registry
        .attach(
            project.clone(),
            chat_a.clone(),
            "browser-5",
            "https://claude.ai/",
            1,
        )
        .unwrap();
    assert!(registry.take_over("browser-5"));
    assert_eq!(
        run_pinned_snapshot(&registry, &project, &chat_b, "session-b", "browser-5", None),
        Err(BrowserFailure::UserControl)
    );
    assert!(registry.hand_back("browser-5"));
    assert!(matches!(
        run_pinned_snapshot(&registry, &project, &chat_b, "session-b", "browser-5", None),
        Ok(BrowserResult::SnapshotPage { .. })
    ));
}
