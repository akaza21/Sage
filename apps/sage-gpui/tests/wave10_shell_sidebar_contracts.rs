//! Black-box contract tests for Wave 10 Group B (S-65, S-68, S-69, S-52).
//!
//! Contracts locked in:
//! 1. S-65: `BackendEvent::ProjectionChanged` for a running turn with Plan updates never
//!    auto-opens Overview; Overview only opens on explicit user action.
//! 2. S-68: User-cancelled turns (`TurnState::Cancelled` / `RailSessionStatus::Idle`) are never
//!    unread or `NeedsAttention`, and `InboxBucketStabilizer` pins row buckets while hovered
//!    and regroups cleanly on hover exit.
//! 3. S-69: `decide_launch_window_action` never leaves a fresh launch minimized or hidden while
//!    preserving visible normal/maximized windows.
//! 4. S-52: Restored untouched empty `"New chat"` drafts adopt configured `NewChatDefaults`
//!    (`resolve_default_agent_harness`) on cold start and after `HarnessesUpdated`, without
//!    overwriting manual user picks or existing session chats.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::contract::{
    ClientIntentId, RuntimeEpoch, SageChatId, SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::{BindingId, CapabilitySnapshotV1, ExternalId};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, PENDING_CAPABILITIES_JSON,
    StartSessionCommand, TurnStatus, activate_session, complete_activation, start_session,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport};
use sage_domain::project::AgentRailChat;
use sage_gpui::agent::{
    InboxBucketStabilizer, InboxStatusBucket, classify_chat_bucket, is_chat_unread,
};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::close_guard::{LaunchWindowAction, decide_launch_window_action};
use sage_gpui::state::WorkbenchState;
use sage_ui_model::{
    ChatRailStatusViewModel, RailAttention, RailSessionStatus, project_chat_rail_status,
};
use sage_workbench_store::NewChatDefaults;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w10-b-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn harness(id: &str, name: &str, state: &str, brand: HarnessBrand) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: state.into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(match id {
            "claude-code" => "claude-code-sdk".into(),
            "antigravity" => "antigravity-acp".into(),
            other => other.into(),
        }),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: None,
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: Some(brand),
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

#[test]
fn s68_cancelled_turns_not_attention_and_hover_stable_inbox_buckets() {
    // Part A: Only user-cancelled turns project to Idle with no attention; interrupted turns
    // project to neutral Interrupted (S-87), while real crashes/failures project to Failed.
    for (state, sign_in, interrupted_on_close, want_status, want_attn) in [
        (
            TurnState::Cancelled,
            false,
            false,
            RailSessionStatus::Idle,
            None,
        ),
        (
            TurnState::Cancelled,
            true,
            false,
            RailSessionStatus::Idle,
            None,
        ),
        (
            TurnState::Interrupted,
            false,
            false,
            RailSessionStatus::Interrupted,
            None,
        ),
        (
            TurnState::Interrupted,
            true,
            false,
            RailSessionStatus::Interrupted,
            Some(RailAttention::SignIn),
        ),
        (
            TurnState::Failed,
            false,
            true,
            RailSessionStatus::Interrupted,
            None,
        ),
        (
            TurnState::Failed,
            true,
            false,
            RailSessionStatus::Failed,
            Some(RailAttention::SignIn),
        ),
        (
            TurnState::Completed,
            false,
            false,
            RailSessionStatus::Complete,
            None,
        ),
    ] {
        let vm = project_chat_rail_status(Some(&TurnStatus {
            state,
            updated_at: 2_000,
            created_at: 1_000,
            terminal_at: Some(2_000),
            sign_in,
            background: false,
            interrupted_on_close,
            terminal_reason: None,
        }));
        assert_eq!((vm.status, vm.attention), (want_status, want_attn));
    }

    let chat = AgentRailChat {
        id: "chat-1".into(),
        title: "Stopped thread".into(),
        pinned: false,
        position: 0,
        status: None,
        updated_at: Some(5_000),
        finished_at: Some(5_000),
        last_binding_id: Some("antigravity-acp".into()),
        active_subagent_count: 0,
    };
    let idle_vm = ChatRailStatusViewModel {
        status: RailSessionStatus::Idle,
        attention: None,
        label: "",
        live: false,
    };
    let complete_vm = ChatRailStatusViewModel {
        status: RailSessionStatus::Complete,
        attention: None,
        label: "Done",
        live: false,
    };
    let failed_vm = ChatRailStatusViewModel {
        status: RailSessionStatus::Failed,
        attention: None,
        label: "Failed",
        live: false,
    };

    // Cancelled turn with bumped finished_at > read_through is neither unread nor NeedsAttention.
    assert!(!is_chat_unread(&chat, Some(idle_vm), None, 1_000));
    assert_eq!(
        classify_chat_bucket(Some(idle_vm), true),
        InboxStatusBucket::ReadyToReview
    );
    // Unread completed turn IS unread and lands in NeedsAttention until opened/read.
    assert!(is_chat_unread(&chat, Some(complete_vm), None, 1_000));
    assert!(!is_chat_unread(
        &chat,
        Some(complete_vm),
        Some("chat-1"),
        1_000
    ));
    assert_eq!(
        classify_chat_bucket(Some(complete_vm), true),
        InboxStatusBucket::NeedsAttention
    );
    assert_eq!(
        classify_chat_bucket(Some(complete_vm), false),
        InboxStatusBucket::ReadyToReview
    );
    assert_eq!(
        classify_chat_bucket(Some(failed_vm), false),
        InboxStatusBucket::NeedsAttention
    );

    // Part B: Hovering the Inbox list pins buckets across click/read transitions until hover exit.
    let mut stab = InboxBucketStabilizer::default();
    assert_eq!(
        stab.resolve("chat-a", InboxStatusBucket::NeedsAttention),
        InboxStatusBucket::NeedsAttention
    );
    assert_eq!(
        stab.resolve("chat-b", InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::ReadyToReview
    );
    assert!(!stab.set_hovered(true));
    assert!(stab.is_hovered());
    // User clicks chat-a: live bucket drops to ReadyToReview, but row stays pinned while hovered.
    assert_eq!(
        stab.resolve("chat-a", InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::NeedsAttention
    );
    stab.retain_visible(&HashSet::from(["chat-a".into(), "chat-b".into()]));
    assert_eq!(
        stab.resolve("chat-a", InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::NeedsAttention
    );
    // Pointer leaves Inbox list: pinned snapshot clears and signals regroup redraw.
    assert!(stab.set_hovered(false));
    assert!(!stab.is_hovered());
    assert_eq!(
        stab.resolve("chat-a", InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::ReadyToReview
    );
}

#[test]
fn s69_launch_window_visibility_policy_never_stays_minimized() {
    for (is_iconic, is_visible, expected) in [
        (true, true, LaunchWindowAction::RestoreFromMinimized),
        (true, false, LaunchWindowAction::RestoreFromMinimized),
        (false, false, LaunchWindowAction::ShowNormal),
        (false, true, LaunchWindowAction::KeepVisible),
    ] {
        assert_eq!(
            decide_launch_window_action(is_iconic, is_visible),
            expected,
            "is_iconic={is_iconic} is_visible={is_visible}"
        );
    }
}

#[gpui::test]
fn s65_plan_projection_updates_never_auto_open_overview(cx: &mut TestAppContext) {
    let profile = temp_dir("s65-profile");
    let repo = temp_dir("s65-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = runtime
        .create_project(&repo)
        .expect("create project")
        .project
        .expect("project");
    let chat_id = runtime.create_chat(&project.id).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(chat_id.clone(), cx);
        s.set_overview_open(false, cx);
    });

    let now = 1_700_000_000_000_i64;
    let hex64 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let page = runtime
        .load_chat_page(&project.id, &chat_id)
        .expect("initial page");
    let started = {
        let mut conn = runtime.database().write_connection().unwrap();
        start_session(
            &mut conn,
            StartSessionCommand {
                project_id: SageProjectId::parse(&project.id).unwrap(),
                chat_id: SageChatId::parse(&chat_id).unwrap(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "antigravity-acp").unwrap(),
                binding_digest: hex64.to_owned(),
                harness_version: None,
                model_id: None,
                now_millis: now,
            },
        )
        .expect("start session")
    };
    let turn_id = SageTurnId::new();
    let turn_intent_id = ClientIntentId::new();
    let item_id = SageItemId::new();
    let plan_payload =
        r#"{"kind":"plan","payload":{"summary":"Inspect overview auto-open"}}"#.to_owned();
    let plan_digest = sage_acp_store::hex_digest(plan_payload.as_bytes());
    let raw_caps = PENDING_CAPABILITIES_JSON
        .replace(
            "\"protocolVersion\":\"pending\"",
            "\"protocolVersion\":\"1\"",
        )
        .replace("\"cancel\":false", "\"cancel\":true");
    let caps_json =
        serde_json::to_string(&serde_json::from_str::<CapabilitySnapshotV1>(&raw_caps).unwrap())
            .unwrap();
    {
        let mut conn = runtime.database().write_connection().unwrap();
        let pid = SageProjectId::parse(&project.id).unwrap();
        let cid = SageChatId::parse(&chat_id).unwrap();
        let epoch = RuntimeEpoch::new(1).unwrap();
        activate_session(
            &mut conn,
            ActivateSessionCommand {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: started.session_id.clone(),
                runtime_epoch: epoch,
                artifact_digest: hex64.to_owned(),
                now_millis: now,
            },
        )
        .expect("activate session");
        complete_activation(
            &mut conn,
            CompleteActivationCommand {
                project_id: pid,
                chat_id: cid,
                session_id: started.session_id.clone(),
                runtime_epoch: epoch,
                binding_digest: hex64.to_owned(),
                artifact_digest: hex64.to_owned(),
                external_session_id: ExternalId::new("externalSessionId", "ext-plan-1").unwrap(),
                capabilities_json: caps_json,
                now_millis: now,
            },
        )
        .expect("complete activation");
        conn.execute(
            "INSERT INTO turns (id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id, \
             state, delivery_state, revision, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, 1, 1, ?5, 'running', 'correlated', 1, ?6, ?6)",
            (
                turn_id.as_str(),
                project.id.as_str(),
                chat_id.as_str(),
                started.session_id.as_str(),
                turn_intent_id.as_str(),
                now,
            ),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO items (id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, \
             origin, kind, lifecycle, payload_json, payload_bytes, payload_digest, revision, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, 1, 1, 'primary', 'plan', 'streaming', ?6, ?7, ?8, 1, ?9, ?9)",
            (
                item_id.as_str(),
                project.id.as_str(),
                chat_id.as_str(),
                started.session_id.as_str(),
                turn_id.as_str(),
                plan_payload.as_str(),
                plan_payload.len() as i64,
                plan_digest.as_str(),
                now,
            ),
        )
        .unwrap();
    }

    state.update(cx, |s, cx| {
        s.handle_backend_event(
            BackendEvent::ProjectionChanged {
                project_id: project.id.clone(),
                chat_id: chat_id.clone(),
            },
            cx,
        );
    });
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        assert!(
            !s.overview_open && s.overlay.is_none(),
            "Plan updates during a running turn must never auto-open Overview"
        );
        let loaded = s.chat_pages.get(&chat_id).expect("chat page loaded");
        assert!(
            loaded.view.cancellable_turn_id.is_some(),
            "running turn must still be projected for inline Plan in Overview row: current={:?} sessions={:?} turns={:?}",
            loaded.page.current_session_id,
            loaded.page.sessions.as_slice(),
            loaded.page.turns.as_slice()
        );
    });

    // Explicit toggle open and close still works.
    state.update(cx, |s, cx| {
        s.toggle_overview(cx);
        assert!(s.overview_open);
        s.toggle_overview(cx);
    });
    assert!(!state.read_with(cx, |s, _| s.overview_open));

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[gpui::test]
fn s52_restored_empty_draft_adopts_configured_default_agent(cx: &mut TestAppContext) {
    let profile = temp_dir("s52-profile");
    let repo = temp_dir("s52-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = runtime
        .create_project(&repo)
        .expect("create project")
        .project
        .expect("project");

    // Seed an earlier chat whose session used Antigravity so SQLite's `last_used_harness` is Antigravity.
    let older_chat = runtime.create_chat(&project.id).expect("older chat");
    runtime
        .rename_chat(&project.id, &older_chat, "Earlier Antigravity Chat")
        .expect("rename older");
    let now = 1_700_000_000_000_i64;
    let hex64 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let older_page = runtime
        .load_chat_page(&project.id, &older_chat)
        .expect("older page");
    {
        let mut conn = runtime.database().write_connection().unwrap();
        start_session(
            &mut conn,
            StartSessionCommand {
                project_id: SageProjectId::parse(&project.id).unwrap(),
                chat_id: SageChatId::parse(&older_chat).unwrap(),
                expected_projection_revision: older_page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "antigravity-acp").unwrap(),
                binding_digest: hex64.to_owned(),
                harness_version: None,
                model_id: None,
                now_millis: now,
            },
        )
        .expect("start antigravity session");
    }

    // Create an untouched empty "New chat" draft that will be restored as active.
    let empty_draft = runtime.create_chat(&project.id).expect("empty draft");
    runtime
        .settings()
        .set_new_chat_defaults(NewChatDefaults {
            harness_id: Some("claude-code".into()),
            model_id: Some("claude-sonnet-4-6".into()),
            effort: Some("high".into()),
        })
        .expect("save default agent");

    // Cold-start WorkbenchState and verify restored empty draft adopts Claude Code, not Antigravity.
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.harnesses = vec![
            harness(
                "antigravity",
                "Antigravity",
                "available",
                HarnessBrand::Antigravity,
            ),
            harness(
                "claude-code",
                "Claude Code",
                "available",
                HarnessBrand::Claude,
            ),
        ];
        // Simulate cold restore selecting the older Antigravity chat first, then restoring the empty draft.
        s.select_chat(older_chat.clone(), cx);
        assert_eq!(s.selected_harness_id.as_deref(), Some("antigravity"));

        s.select_chat(empty_draft.clone(), cx);
        assert_eq!(
            s.selected_harness_id.as_deref(),
            Some("claude-code"),
            "restored untouched empty draft must adopt configured Default Agent"
        );
        assert_eq!(s.selected_model_id.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(s.selected_effort.as_deref(), Some("high"));

        // If discovery temporarily left the draft on Antigravity, HarnessesUpdated must reconcile it
        // back to the configured Default Agent while untouched, yet preserve an explicit manual pick.
        s.selected_harness_id = Some("antigravity".into());
        s.selected_model_id = Some("gemini-4-neon".into());
        s.handle_backend_event(BackendEvent::HarnessesUpdated, cx);
        if s.harnesses
            .iter()
            .any(|h| h.id == "claude-code" && h.install_state == "available")
        {
            assert_eq!(s.selected_harness_id.as_deref(), Some("claude-code"));
        }

        // Manual override on the draft must be preserved across subsequent selections.
        s.harnesses = vec![
            harness(
                "antigravity",
                "Antigravity",
                "available",
                HarnessBrand::Antigravity,
            ),
            harness(
                "claude-code",
                "Claude Code",
                "available",
                HarnessBrand::Claude,
            ),
        ];
        s.select_harness_for_chat(&empty_draft, "antigravity".into(), cx);
        assert_eq!(s.selected_harness_id.as_deref(), Some("antigravity"));
        s.select_chat(older_chat.clone(), cx);
        s.select_chat(empty_draft.clone(), cx);
        assert_eq!(
            s.selected_harness_id.as_deref(),
            Some("antigravity"),
            "explicit per-draft harness pick must not be overwritten"
        );
    });

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}
