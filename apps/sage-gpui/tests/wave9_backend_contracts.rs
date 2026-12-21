//! Black-box contract tests for Wave 9 backend runtime fixes.
//!
//! Contracts locked in:
//! 1. S-57: Lowering a chat's access mode from `FullAccess -> ReadOnly` while a session/subagent
//!    is active immediately makes `resolve_harness_turn_access` resolve `ReadOnly` (both via
//!    `BackendRuntime::set_chat_access_mode` and via direct `SettingsStore::set_chat_access`).
//! 2. S-61: `BackendRuntime::load_chat_page_with_cursor` loads chat pages with an explicit cursor.

use std::fs;
use std::path::PathBuf;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{StartSessionCommand, start_session};
use sage_gpui::runtime::BackendRuntime;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w9-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn lowering_chat_access_mode_immediately_governs_harness_started_turns_and_cursor_loads() {
    let profile = temp_dir("s57-profile");
    let repo = temp_dir("s57-repo");
    fs::write(repo.join("sample.txt"), "needle line one\n").unwrap();

    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = rt.create_project(&repo).expect("create project");
    let project_id = snap.project.expect("project").id;
    let chat_id = rt.create_chat(&project_id).expect("create chat");

    let page = rt
        .load_chat_page_with_cursor(&project_id, &chat_id, None)
        .expect("load_chat_page_with_cursor");
    assert!(page.turns.as_slice().is_empty());

    let proj = SageProjectId::parse(&project_id).unwrap();
    let chat = SageChatId::parse(&chat_id).unwrap();
    let started = {
        let mut conn = rt.database().write_connection().unwrap();
        start_session(
            &mut conn,
            StartSessionCommand {
                project_id: proj.clone(),
                chat_id: chat.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                binding_id: sage_acp_protocol::intent::BindingId::new(
                    "bindingId",
                    "claude-code-sdk",
                )
                .unwrap(),
                binding_digest: "a".repeat(64),
                harness_version: None,
                model_id: None,
                now_millis: 100,
            },
        )
        .expect("start durable session")
    };
    let session_id: SageAgentSessionId = started.session_id;
    let owner = RuntimeOwner {
        project_id: proj,
        chat_id: chat,
        session_id: session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };

    // Simulate an active turn authorized at FullAccess, then user lowers to ReadOnly while
    // background subagents are still running.
    rt.set_chat_access_mode(
        &project_id,
        &chat_id,
        Some("claude-code-sdk"),
        SessionAccessMode::FullAccess,
    )
    .expect("grant full access");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::FullAccess, Some("bypassPermissions")))
    );

    rt.set_chat_access_mode(&project_id, &chat_id, None, SessionAccessMode::ReadOnly)
        .expect("lower to read-only");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::ReadOnly, None))
    );

    // Also prove live settings.db reads win even if updated directly without touching the registry.
    rt.settings()
        .set_chat_access(session_id.as_str(), SessionAccessMode::Ask, 200)
        .expect("persist ask");
    assert_eq!(
        rt.resolve_harness_turn_access(&owner),
        Some((SessionAccessMode::Ask, Some("default")))
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn startup_reconcile_before_discovery_does_not_orphan_delegated_subthreads() {
    let profile = temp_dir("reconcile-profile");
    let repo = temp_dir("reconcile-repo");
    fs::write(repo.join("sample.txt"), "ok\n").unwrap();

    let (project_id, parent_id, child_id, missing_parent_id, missing_child_id) = {
        let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
        let snap = rt.create_project(&repo).expect("create project");
        let project_id = snap.project.expect("project").id;
        let parent_id = rt.create_chat(&project_id).expect("create parent chat");
        let page = rt
            .load_chat_page_with_cursor(&project_id, &parent_id, None)
            .expect("load parent page");
        {
            let mut conn = rt.database().write_connection().unwrap();
            start_session(
                &mut conn,
                StartSessionCommand {
                    project_id: SageProjectId::parse(&project_id).unwrap(),
                    chat_id: SageChatId::parse(&parent_id).unwrap(),
                    expected_projection_revision: page.projection_revision,
                    client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                    binding_id: sage_acp_protocol::intent::BindingId::new(
                        "bindingId",
                        "claude-code-sdk",
                    )
                    .unwrap(),
                    binding_digest: "a".repeat(64),
                    harness_version: None,
                    model_id: None,
                    now_millis: 100,
                },
            )
            .expect("start parent session");
        }
        let outcome = sage_workbench_store::create_delegated_subthread(
            rt.database(),
            sage_workbench_store::CreateSubthreadInput {
                project_id: &project_id,
                parent_chat_id: &parent_id,
                parent_turn_id: None,
                title: "Neon Audit",
                role: "review",
                binding_id: Some("antigravity-acp"),
                model_id: Some("Gemini 4 Neon"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
                wake_mode: sage_workbench_store::WakeMode::Always,
                wait_reason: None,
                initial_prompt: "Audit security",
                client_request: None,
            },
            |_| "{}".to_owned(),
        )
        .expect("create delegated subthread");
        let child = match outcome {
            sage_workbench_store::CreateSubthreadOutcome::Created(c) => c,
            sage_workbench_store::CreateSubthreadOutcome::Replayed(_) => {
                panic!("unexpected replay")
            }
        };
        sage_workbench_store::transition_subthread_state(
            rt.database(),
            sage_workbench_store::TransitionRequest {
                project_id: &project_id,
                child_chat_id: &child.child_chat_id,
                allowed_from: &[sage_workbench_store::SubthreadState::Queued],
                to_state: sage_workbench_store::SubthreadState::Completed,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: true,
                progress_at_ms: None,
            },
        )
        .expect("mark child completed");
        // Seed a second parent on `opencode` with an invalid override path so discovery
        // deterministically reports `opencode` as unavailable on any machine (TS3 / RC1).
        rt.settings()
            .set_harness_override(
                "opencode",
                Some(repo.join("missing-opencode-bin").to_string_lossy().as_ref()),
                None,
            )
            .expect("override missing opencode bin");
        let missing_parent_id = rt.create_chat(&project_id).expect("create missing parent");
        let missing_page = rt
            .load_chat_page_with_cursor(&project_id, &missing_parent_id, None)
            .expect("load missing parent page");
        {
            let mut conn = rt.database().write_connection().unwrap();
            start_session(
                &mut conn,
                StartSessionCommand {
                    project_id: SageProjectId::parse(&project_id).unwrap(),
                    chat_id: SageChatId::parse(&missing_parent_id).unwrap(),
                    expected_projection_revision: missing_page.projection_revision,
                    client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                    binding_id: sage_acp_protocol::intent::BindingId::new(
                        "bindingId",
                        "opencode-acp",
                    )
                    .unwrap(),
                    binding_digest: "b".repeat(64),
                    harness_version: None,
                    model_id: None,
                    now_millis: 100,
                },
            )
            .expect("start missing parent session");
        }
        let missing_child = match sage_workbench_store::create_delegated_subthread(
            rt.database(),
            sage_workbench_store::CreateSubthreadInput {
                project_id: &project_id,
                parent_chat_id: &missing_parent_id,
                parent_turn_id: None,
                title: "Pi Worker",
                role: "review",
                binding_id: Some("pi-rpc"),
                model_id: None,
                effort: None,
                access_mode: "readOnly",
                workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
                wake_mode: sage_workbench_store::WakeMode::Always,
                wait_reason: None,
                initial_prompt: "Check lint",
                client_request: None,
            },
            |_| "{}".to_owned(),
        )
        .expect("create missing-parent child")
        {
            sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
            sage_workbench_store::CreateSubthreadOutcome::Replayed(_) => {
                panic!("unexpected replay")
            }
        };
        sage_workbench_store::transition_subthread_state(
            rt.database(),
            sage_workbench_store::TransitionRequest {
                project_id: &project_id,
                child_chat_id: &missing_child,
                allowed_from: &[sage_workbench_store::SubthreadState::Queued],
                to_state: sage_workbench_store::SubthreadState::Completed,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: true,
                progress_at_ms: None,
            },
        )
        .expect("mark missing child completed");
        (
            project_id,
            parent_id,
            child.child_chat_id,
            missing_parent_id,
            missing_child,
        )
    };

    // 1. Reopen runtime without CLI discovery: deterministic await proves startup crash recovery
    // does NOT orphan completed subthreads while bindings are still detecting (TS3).
    let rt2 = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    rt2.wait_startup_reconcile();
    let rows = rt2.list_delegated_subthreads(&project_id, &parent_id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subthread_id, child_id);
    assert_eq!(
        rows[0].state,
        sage_workbench_store::SubthreadState::Completed
    );
    assert_ne!(rows[0].state_reason.as_deref(), Some("bindingMissing"));

    // 2. First discovery settles -> confirmed-missing parent (`opencode`) is orphaned, while
    // a mid-session AwaitingApproval child and a Starting child created before rediscovery
    // stay untouched across subsequent rediscoveries (RC1).
    rt2.rediscover_harnesses_blocking();
    let missing_rows = rt2.list_delegated_subthreads(&project_id, &missing_parent_id);
    assert_eq!(missing_rows.len(), 1);
    assert_eq!(missing_rows[0].subthread_id, missing_child_id);
    assert_eq!(
        missing_rows[0].state,
        sage_workbench_store::SubthreadState::Orphaned
    );
    assert_eq!(
        missing_rows[0].state_reason.as_deref(),
        Some("bindingMissing")
    );

    let approval_child = match sage_workbench_store::create_delegated_subthread(
        rt2.database(),
        sage_workbench_store::CreateSubthreadInput {
            project_id: &project_id,
            parent_chat_id: &parent_id,
            parent_turn_id: None,
            title: "Pending Approval",
            role: "review",
            binding_id: Some("antigravity-acp"),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
            wake_mode: sage_workbench_store::WakeMode::Always,
            wait_reason: Some(sage_workbench_store::WaitReason::SpawnApproval),
            initial_prompt: "Wait for Allow",
            client_request: None,
        },
        |_| "{}".to_owned(),
    )
    .expect("create approval child")
    {
        sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
        sage_workbench_store::CreateSubthreadOutcome::Replayed(_) => panic!("unexpected replay"),
    };
    let starting_child = match sage_workbench_store::create_delegated_subthread(
        rt2.database(),
        sage_workbench_store::CreateSubthreadInput {
            project_id: &project_id,
            parent_chat_id: &parent_id,
            parent_turn_id: None,
            title: "In-Flight Starting",
            role: "review",
            binding_id: Some("antigravity-acp"),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
            wake_mode: sage_workbench_store::WakeMode::Always,
            wait_reason: None,
            initial_prompt: "Starting now",
            client_request: None,
        },
        |_| "{}".to_owned(),
    )
    .expect("create starting child")
    {
        sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
        sage_workbench_store::CreateSubthreadOutcome::Replayed(_) => panic!("unexpected replay"),
    };
    sage_workbench_store::transition_subthread_state(
        rt2.database(),
        sage_workbench_store::TransitionRequest {
            project_id: &project_id,
            child_chat_id: &starting_child,
            allowed_from: &[sage_workbench_store::SubthreadState::Queued],
            to_state: sage_workbench_store::SubthreadState::Starting,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: false,
            progress_at_ms: None,
        },
    )
    .expect("mark starting");

    // Mid-session rediscovery (Refresh / focus drift / binding heal) MUST NOT cancel pending
    // F1 approvals or fail starting children.
    rt2.rediscover_harnesses_blocking();
    let live_rows = rt2.list_delegated_subthreads(&project_id, &parent_id);
    let approval_view = live_rows
        .iter()
        .find(|r| r.subthread_id == approval_child)
        .expect("approval row");
    assert_eq!(
        (approval_view.state, approval_view.wait_reason),
        (
            sage_workbench_store::SubthreadState::Queued,
            Some(sage_workbench_store::WaitReason::SpawnApproval)
        )
    );
    let starting_view = live_rows
        .iter()
        .find(|r| r.subthread_id == starting_child)
        .expect("starting row");
    assert_eq!(
        starting_view.state,
        sage_workbench_store::SubthreadState::Starting
    );

    // Delegated child access mode maps ReadOnly onto safe Plan mode on native-mode bindings
    // (Claude SDK, Antigravity ACP) while keeping ReadOnly on Codex/Pi, and parent wakes (None)
    // preserve the parent session's saved access mode.
    for (binding, req_mode, expected) in [
        (
            "claude-code-sdk",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::Plan,
        ),
        (
            "antigravity-acp",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::Plan,
        ),
        (
            "codex-app-server",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::ReadOnly,
        ),
        (
            "pi-rpc",
            Some(SessionAccessMode::ReadOnly),
            SessionAccessMode::ReadOnly,
        ),
    ] {
        assert_eq!(
            rt2.resolve_delegated_access_mode(&project_id, &child_id, binding, req_mode),
            expected,
            "binding={binding}"
        );
    }
    rt2.set_chat_access_mode(
        &project_id,
        &parent_id,
        Some("claude-code-sdk"),
        SessionAccessMode::Auto,
    )
    .expect("set parent auto");
    assert_eq!(
        rt2.resolve_delegated_access_mode(&project_id, &parent_id, "claude-code-sdk", None),
        SessionAccessMode::Auto
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}
