//! Wave 13 black-box contract tests:
//! 1. S-98: Cold start with persisted `chat_read_marks` classifies read finished chats into
//!    `ReadyToReview` (never `NeedsAttention`), and `InboxBucketStabilizer::clear_pins` /
//!    `invalidate_chat` clear stale pins on status/read-mark updates.
//! 2. S-94: Restored `split_chats` forces `active_chat_id` into the pair on startup so the first
//!    sidebar click replaces the focused split pane immediately.
//! 3. S-96 + S-101: `count_loaded_turns_find_matches` counts both `ItemContent::UserPrompt` and
//!    `ItemContent::Text { role: User }` using the user-bubble parser (ignoring fence delimiters),
//!    and >64 (80) unmounted Markdown items stay cached in one Find pass without FIFO thrash.
//! 4. S-99: `resolve_agent_layout` temporarily collapses split to 1 chat + inline right pane when
//!    two 420px chats + 280px right pane don't fit, and restores split when the right pane closes.
//! 5. S-100: Out-of-order access-mode persistence drops stale writes so final grant in memory and
//!    SQLite always equals the last click.
//! 6. S-103: Typed `'appClosed'` terminal reason maps to `RailSessionStatus::Interrupted` and calm
//!    `"Interrupted when Sage closed"` copy, while `'other'` and `'harnessExited'` stay `Failed`.
//! 7. S-104 + S-105: `EarlierTurnsState` tracks newer-page error + backoff, and exited background
//!    terminals survive project switch while global cap reaps only the oldest exited tab.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, ClientIntentId, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId,
    SageChatId, SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ConfigId, ConfigMutation, ConfigValue};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, StartSessionCommand, TextRole, TurnProjection,
    TurnStatus, TurnTerminalReasonProjection, load_chat_status, record_session_config_choice,
    start_session,
};
use sage_domain::chat::AgentChatSplit;
use sage_domain::project::AgentRailChat;
use sage_gpui::agent::error_format::{TurnErrorSeverity, format_turn_error};
use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectionScope};
use sage_gpui::agent::{
    EarlierTurnsState, InboxBucketStabilizer, InboxStatusBucket, LOAD_ERROR_BACKOFF_SECS,
    UnmountedFindParseCache, classify_chat_bucket, count_loaded_turns_find_matches, is_chat_unread,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{AgentRightPaneMode, WorkbenchState, resolve_agent_layout};
use sage_gpui::terminal::{
    MAX_TERMINAL_TABS, TerminalCapacityError, TerminalProjectAuthority, TerminalTabRegistry,
};
use sage_ui_model::{RailSessionStatus, project_chat_page, project_chat_rail_status};
use sage_workbench_store::ChatReadMark;
use uuid::Uuid;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-w13-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn open_runtime(&self) -> BackendRuntime {
        let profile = self.0.join("profile");
        fs::create_dir_all(&profile).unwrap();
        BackendRuntime::open_in(profile).expect("open runtime")
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn s98_cold_start_read_marks_place_read_finished_chats_in_ready_to_review() {
    let guard = TempDirGuard::new("s98");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid = rt.create_chat(&pid).unwrap();
    rt.settings()
        .mark_chat_read(
            &ChatReadMark {
                chat_id: cid.clone(),
                read_through: 5000,
            },
            &[],
        )
        .unwrap();

    // Cold-start synchronous read-mark load from settings.db.
    let marks = rt.settings().chat_read_marks().unwrap();
    let read_through = marks
        .marks
        .iter()
        .find(|m| m.chat_id == cid)
        .map(|m| m.read_through)
        .unwrap_or(0);
    assert_eq!(read_through, 5000);

    let rail_chat = AgentRailChat {
        id: cid.clone(),
        title: "Finished chat".into(),
        pinned: false,
        position: 0,
        status: None,
        updated_at: Some(4000),
        finished_at: Some(4000),
        last_binding_id: Some("claude-acp".into()),
        active_subagent_count: 0,
    };
    let finished_vm = project_chat_rail_status(Some(&TurnStatus {
        state: TurnState::Completed,
        sign_in: false,
        interrupted_on_close: false,
        terminal_reason: None,
        background: false,
        updated_at: 4000,
        created_at: 1000,
        terminal_at: Some(4000),
    }));
    let unread = is_chat_unread(&rail_chat, Some(finished_vm), None, read_through);
    assert!(!unread, "read finished chat must not be marked unread");
    assert_eq!(
        classify_chat_bucket(Some(finished_vm), unread),
        InboxStatusBucket::ReadyToReview
    );

    // Stale hover pin from pre-load is cleared on initial load (`clear_pins`) and per-chat
    // updates (`invalidate_chat`).
    let mut stab = InboxBucketStabilizer::default();
    stab.set_hovered(true);
    assert_eq!(
        stab.resolve(&cid, InboxStatusBucket::NeedsAttention),
        InboxStatusBucket::NeedsAttention
    );
    stab.invalidate_chat(&cid);
    assert_eq!(
        stab.resolve(&cid, InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::ReadyToReview
    );
    stab.clear_pins();
    assert_eq!(
        stab.resolve(&cid, InboxStatusBucket::ReadyToReview),
        InboxStatusBucket::ReadyToReview
    );
}

#[gpui::test]
fn s94_restored_split_forces_active_chat_into_pair_and_first_click_opens_chat(
    cx: &mut TestAppContext,
) {
    let guard = TempDirGuard::new("s94");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let c1 = rt.create_chat(&pid).unwrap();
    let c2 = rt.create_chat(&pid).unwrap();
    let c3 = rt.create_chat(&pid).unwrap();

    // Persist split (c1 | c2) while c3 is newest (first rail chat) so default bootstrap
    // selection would otherwise leave active_chat_id outside split_chats.
    rt.settings()
        .set_agent_chat_split(AgentChatSplit {
            project_id: pid.clone(),
            primary_chat_id: c1.clone(),
            secondary_chat_id: c2.clone(),
            split_percent: 50,
        })
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.reload_bootstrap();
        let split = s.split_chats.clone().expect("split should restore");
        let active = s.active_chat_id.as_deref().expect("active chat set");
        assert!(
            active == split.primary_chat_id || active == split.secondary_chat_id,
            "restored active_chat_id ({active}) must belong to split ({split:?})"
        );
        // First sidebar click on c3 immediately opens c3 in the focused pane.
        s.select_chat(c3.clone(), cx);
        let updated_split = s.split_chats.clone().expect("split remains active");
        assert_eq!(s.active_chat_id.as_deref(), Some(c3.as_str()));
        assert!(
            updated_split.primary_chat_id == c3 || updated_split.secondary_chat_id == c3,
            "first click must place clicked chat into the visible split pair: {updated_split:?}"
        );
    });
}

#[gpui::test]
fn s96_s101_find_counts_text_user_prompts_and_handles_over_64_unmounted_items(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let guard = TempDirGuard::new("s96");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid_str = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid_str = rt.create_chat(&pid_str).unwrap();
    let template = rt.load_chat_page(&pid_str, &cid_str).unwrap();
    let pid = template.project_id.clone();
    let cid = template.chat_id.clone();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();

    let make_text_item =
        |tid: &SageTurnId, ordinal: u64, role: TextRole, text: &str| ItemProjection {
            id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
            project_id: pid.clone(),
            chat_id: cid.clone(),
            session_id: sid.clone(),
            turn_id: tid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1000,
            updated_at: 2000,
            terminal_at: Some(2000),
            tool_state: None,
            content: ItemContent::Text {
                role,
                text: SafeText::new("text", text).unwrap(),
                phase: None,
            },
        };
    let make_turn = |tid: SageTurnId, items: Vec<ItemProjection>| TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid,
        session_id: sid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1000,
        updated_at: 2000,
        terminal_at: Some(2000),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };

    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let mut cache = UnmountedFindParseCache::default();

    // S-96: Text { role: User } prompt containing a unique word + code fences (hidden in bubble).
    let tid1 = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let user_turn = make_turn(
        tid1.clone(),
        vec![
            make_text_item(
                &tid1,
                1,
                TextRole::User,
                "Write a 2000-word essay about rivers.\n```rust\nlet x = 1;\n```",
            ),
            make_text_item(&tid1, 2, TextRole::Assistant, "Rivers flow to the sea."),
        ],
    );
    let mut page1 = template.clone();
    page1.turns = BoundedVec::new("turns", vec![user_turn]).unwrap();
    let vm1 = project_chat_page(&page1);
    let pair1 = [(&vm1.turns[0], &page1.turns.as_slice()[0])];
    let essay_count =
        cx.update(|cx| count_loaded_turns_find_matches(&pair1, "essay", scope, &mut cache, cx));
    assert_eq!(essay_count, 1, "Text{{User}} prompt must be counted");
    let fence_count =
        cx.update(|cx| count_loaded_turns_find_matches(&pair1, "```", scope, &mut cache, cx));
    assert_eq!(
        fence_count, 0,
        "hidden user-bubble code fence delimiters must not count"
    );

    // S-101: >64 (80) unmounted Markdown items in one Find pass stay cached with zero thrash.
    let tid2 = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let mut items = Vec::with_capacity(80);
    for i in 0..80u64 {
        items.push(make_text_item(
            &tid2,
            i + 1,
            TextRole::Assistant,
            &format!("Paragraph {i} mentions **river** once."),
        ));
    }
    let mut page2 = template;
    page2.turns = BoundedVec::new("turns", vec![make_turn(tid2, items)]).unwrap();
    let vm2 = project_chat_page(&page2);
    let pair2 = [(&vm2.turns[0], &page2.turns.as_slice()[0])];
    cache.clear();
    let pass1 =
        cx.update(|cx| count_loaded_turns_find_matches(&pair2, "river", scope, &mut cache, cx));
    assert_eq!(pass1, 80);
    assert_eq!(cache.len(), 80, "all 80 items must stay cached in one pass");
    let pass2 =
        cx.update(|cx| count_loaded_turns_find_matches(&pair2, "river", scope, &mut cache, cx));
    assert_eq!(pass2, 80);
    assert_eq!(cache.len(), 80);
}

#[test]
fn s99_split_collapses_temporarily_at_1360px_with_right_pane_and_restores_on_close() {
    let open = resolve_agent_layout(1360.0, 290.0, 6.0, true, false, true, 420.0);
    assert!(
        !open.show_split,
        "at 1360px with 290px sidebar and right pane open, split must collapse to 1 chat"
    );
    assert!(
        matches!(open.right_mode, AgentRightPaneMode::Inline { width } if width >= 280.0),
        "right pane must stay inline, never overlaying a chat: {open:?}"
    );
    let closed = resolve_agent_layout(1360.0, 290.0, 6.0, false, false, true, 420.0);
    assert!(
        closed.show_split,
        "closing the right pane must immediately restore split view"
    );
    assert_eq!(closed.right_mode, AgentRightPaneMode::Hidden);
}

#[test]
fn s100_access_mode_out_of_order_persistence_keeps_last_click_in_memory_and_sqlite() {
    let guard = TempDirGuard::new("s100");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid = rt.create_chat(&pid).unwrap();

    // User clicks rapidly: lower -> raise -> lower.
    let seq1 =
        rt.begin_access_mode_update(&pid, &cid, Some("claude-acp"), SessionAccessMode::ReadOnly);
    let seq2 = rt.begin_access_mode_update(
        &pid,
        &cid,
        Some("claude-acp"),
        SessionAccessMode::FullAccess,
    );
    let seq3 =
        rt.begin_access_mode_update(&pid, &cid, Some("claude-acp"), SessionAccessMode::ReadOnly);

    // Final write lands FIRST, then stale wider write seq2 and seq1 arrive LATE out of order.
    assert!(
        rt.persist_chat_access_mode_if_current(
            &pid,
            &cid,
            Some("claude-acp"),
            SessionAccessMode::ReadOnly,
            seq3,
        )
        .unwrap()
    );
    assert!(
        !rt.persist_chat_access_mode_if_current(
            &pid,
            &cid,
            Some("claude-acp"),
            SessionAccessMode::FullAccess,
            seq2,
        )
        .unwrap()
    );
    assert!(
        !rt.persist_chat_access_mode_if_current(
            &pid,
            &cid,
            Some("claude-acp"),
            SessionAccessMode::ReadOnly,
            seq1,
        )
        .unwrap()
    );

    let owner = RuntimeOwner {
        project_id: SageProjectId::parse(&pid).unwrap(),
        chat_id: SageChatId::parse(&cid).unwrap(),
        session_id: SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    assert_eq!(
        rt.resolve_harness_turn_access(&owner).map(|(m, _)| m),
        Some(SessionAccessMode::ReadOnly),
        "live harness grant must equal last click"
    );
    assert_eq!(
        rt.settings()
            .chat_draft_access(&cid)
            .unwrap()
            .map(|d| d.mode),
        Some(SessionAccessMode::ReadOnly),
        "SQLite persisted grant must equal last click"
    );
}

#[test]
fn s103_typed_app_closed_reason_distinguishes_quit_from_other_failures() {
    let formatted = format_turn_error(
        Some(&TurnTerminalReasonProjection {
            kind: TurnTerminalReason::AppClosed,
            message: Some("custom wording".into()),
            remediation: None,
            resets_at_ms: None,
        }),
        None,
        false,
        0,
    );
    assert_eq!(formatted.severity, TurnErrorSeverity::Interrupted);
    assert_eq!(formatted.title, "Interrupted when Sage closed");

    let guard = TempDirGuard::new("s103");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid_app_closed = rt.create_chat(&pid).unwrap();
    let cid_other_terminated = rt.create_chat(&pid).unwrap();
    let cid_cancelled = rt.create_chat(&pid).unwrap();
    let cid_unknown_kind = rt.create_chat(&pid).unwrap();

    {
        let conn = rt.database().connection();
        let hex64 = "0".repeat(64);
        for (cid, sid, tid, kind, msg) in [
            (
                &cid_app_closed,
                "sess-closed",
                "turn-closed",
                "appClosed",
                "arbitrary custom wording",
            ),
            (
                &cid_other_terminated,
                "sess-term",
                "turn-term",
                "other",
                "harness process was terminated by Sage",
            ),
            (
                &cid_cancelled,
                "sess-cancel",
                "turn-cancel",
                "cancelledByUser",
                "user clicked stop",
            ),
            (
                &cid_unknown_kind,
                "sess-unknown",
                "turn-unknown",
                "futureUnknownReason",
                "from newer schema",
            ),
        ] {
            conn.execute(
                "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,1,'claude-acp',?4,'{}','failed','cold',0,1,1,1000,2000,2000)",
                [sid, pid.as_str(), cid.as_str(), hex64.as_str()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind)
                 VALUES(?1,?2,?3,1,'failed',?4,1000,2000,'restartRecovery')",
                [pid.as_str(), cid.as_str(), sid, hex64.as_str()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,1,1,?1,'failed','correlated',1,1000,2000,2000)",
                [tid, pid.as_str(), cid.as_str(), sid],
            )
            .unwrap();
            if kind == "futureUnknownReason" {
                conn.execute_batch("PRAGMA ignore_check_constraints = ON;")
                    .unwrap();
            }
            conn.execute(
                "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,created_at)
                 VALUES(?1,?2,?3,?4,1,?5,?6,2000)",
                [pid.as_str(), cid.as_str(), sid, tid, kind, msg],
            )
            .unwrap();
            if kind == "futureUnknownReason" {
                conn.execute_batch("PRAGMA ignore_check_constraints = OFF;")
                    .unwrap();
            }
        }
    }

    let conn = rt.database().connection();
    for (cid, want_status, want_reason, desc) in [
        (
            &cid_app_closed,
            RailSessionStatus::Interrupted,
            Some(TurnTerminalReason::AppClosed),
            "appClosed maps to Interrupted",
        ),
        (
            &cid_other_terminated,
            RailSessionStatus::Failed,
            Some(TurnTerminalReason::Other),
            "other/'terminated by Sage' stays Failed",
        ),
        (
            &cid_cancelled,
            RailSessionStatus::Idle,
            Some(TurnTerminalReason::CancelledByUser),
            "cancelledByUser maps to Stopped/Idle",
        ),
        (
            &cid_unknown_kind,
            RailSessionStatus::Idle,
            Some(TurnTerminalReason::CancelledByUser),
            "U4: unknown DB terminal_reason kind must not fail load_chat_status and falls back to Stopped",
        ),
    ] {
        let status = load_chat_status(
            &conn,
            SageProjectId::parse(&pid).unwrap(),
            SageChatId::parse(cid).unwrap(),
            None,
        )
        .expect(desc);
        assert_eq!(
            status.latest_turn.as_ref().and_then(|t| t.terminal_reason),
            want_reason,
            "{desc}"
        );
        assert_eq!(
            project_chat_rail_status(status.latest_turn.as_ref()).status,
            want_status,
            "{desc}"
        );
    }
}

#[test]
fn s104_s105_newer_page_error_and_exited_background_terminals_kept_until_cap() {
    let mut earlier = EarlierTurnsState::default();
    let t0 = Instant::now();
    earlier.record_load_newer_error("Couldn't load newer turns".into(), t0);
    assert_eq!(
        earlier.load_newer_error.as_deref(),
        Some("Couldn't load newer turns")
    );
    assert!(!earlier.can_auto_load_newer(t0 + Duration::from_secs(1)));
    assert!(earlier.can_auto_load_newer(t0 + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS)));
    earlier.clear_load_newer_error();
    assert!(earlier.load_newer_error.is_none());

    // S-105: exited background terminals stay open across project switch; at global cap only the
    // oldest exited tab is reaped.
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let mut reg = TerminalTabRegistry::new();
    let scope_a = auth.current_scope().unwrap();
    for _ in 0..4 {
        let p = reg.begin_spawn(&scope_a, None).unwrap();
        reg.complete_spawn(p.tab_id, &scope_a, &auth);
    }
    reg.mark_ended(2);
    reg.mark_ended(4);
    auth.sync_project(Some("proj-b"));
    let scope_b = auth.current_scope().unwrap();
    for _ in 0..4 {
        let p = reg.begin_spawn(&scope_b, None).unwrap();
        reg.complete_spawn(p.tab_id, &scope_b, &auth);
    }
    assert_eq!(reg.total_count(), MAX_TERMINAL_TABS);
    assert_eq!(
        reg.can_spawn_for("proj-c"),
        Err(TerminalCapacityError::GlobalLimit)
    );
    assert_eq!(reg.reap_oldest_exited_background("proj-c"), Some(2));
    assert_eq!(reg.total_count(), MAX_TERMINAL_TABS - 1);
    assert!(
        reg.other_project_tabs("proj-c")
            .iter()
            .any(|(id, _, _, ended)| *id == 4 && *ended),
        "newer exited background tab must remain open"
    );
}

#[gpui::test]
fn a_used_chat_past_the_remembered_limit_asks_and_shows_it(cx: &mut TestAppContext) {
    let guard = TempDirGuard::new("access-forgotten");
    let rt = guard.open_runtime();
    let repo = guard.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let mut claude = rt
        .harness_definitions()
        .into_iter()
        .find(|h| h.binding_id.as_deref() == Some("claude-code-sdk"))
        .unwrap();
    claude.install_state = "unavailable".into();
    claude.access_modes = sage_acp_core::admitted_modes("claude-code-sdk", true, Ok(()));
    let [used, unused] = [true, false].map(|used| {
        let chat = rt.create_chat(&pid).unwrap();
        let revision = rt.load_chat_page(&pid, &chat).unwrap().projection_revision;
        let mut connection = rt.database().write_connection().unwrap();
        let session_id = start_session(
            &mut connection,
            StartSessionCommand {
                project_id: SageProjectId::parse(&pid).unwrap(),
                chat_id: SageChatId::parse(&chat).unwrap(),
                expected_projection_revision: revision,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "claude-code-sdk").unwrap(),
                binding_digest: "a".repeat(64),
                harness_version: None,
                model_id: None,
                now_millis: 100,
            },
        )
        .unwrap()
        .session_id;
        if used {
            connection.execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind)
                 VALUES(?1,?2,?3,1,'exited',?4,100,100,'expected')",
                [pid.as_str(), chat.as_str(), session_id.as_str(), "a".repeat(64).as_str()],
            )
            .unwrap();
            connection.execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                 VALUES('turn-used',?1,?2,?3,1,0,'intent-used','completed','correlated',1,100,100,100)",
                [pid.as_str(), chat.as_str(), session_id.as_str()],
            )
            .unwrap();
            drop(connection);
            rt.settings()
                .set_chat_access(session_id.as_str(), SessionAccessMode::Plan, 100)
                .unwrap();
        }
        chat
    });
    let shown_and_sent = |chat: &String, page_loaded: bool, cx: &mut TestAppContext| {
        let state = cx.new(|_| WorkbenchState::new(rt.clone()));
        state.update(cx, |s, cx| {
            s.harnesses = vec![claude.clone()];
            s.active_chat_id = None;
            s.chat_selections.clear();
            s.select_chat(chat.clone(), cx);
            s.flush_pending_chat_loads(cx);
        });
        cx.run_until_parked();
        state.update(cx, |s, cx| {
            if page_loaded {
                assert!(s.chat_pages.contains_key(chat));
            } else {
                s.chat_pages.clear();
            }
            s.chat_selections.clear();
            s.active_chat_id = None;
            s.select_chat(chat.clone(), cx);
            assert!(s.queue_prompt(chat, "next".into(), cx));
            (
                s.effective_access_mode_for(chat, false),
                s.queued_prompts_for(chat).last().unwrap().access_mode,
            )
        })
    };
    for page_loaded in [false, true] {
        assert_eq!(
            shown_and_sent(&used, page_loaded, cx),
            (SessionAccessMode::Plan, SessionAccessMode::Plan)
        );
    }
    for other in 0..256 {
        rt.settings()
            .set_chat_access(&format!("other-{other}"), SessionAccessMode::Auto, 200)
            .unwrap();
    }
    for page_loaded in [false, true] {
        assert_eq!(
            shown_and_sent(&used, page_loaded, cx),
            (SessionAccessMode::Ask, SessionAccessMode::Ask),
            "page loaded {page_loaded}"
        );
        assert_eq!(
            shown_and_sent(&unused, page_loaded, cx),
            (SessionAccessMode::Auto, SessionAccessMode::Auto),
            "page loaded {page_loaded}"
        );
    }

    let session = rt.load_chat_page(&pid, &used).unwrap().current_session_id;
    let session = session.unwrap().as_str().to_owned();
    let write = |sql: String| {
        let connection = rt.database().write_connection().unwrap();
        connection.execute_batch(&sql).unwrap();
    };
    write(format!(
        "DELETE FROM chat_session_heads WHERE session_id='{session}';
         UPDATE agent_sessions SET state='closing' WHERE id='{session}';
         UPDATE agent_sessions SET state='failed',terminal_at=updated_at WHERE id='{session}'"
    ));
    let comes_back = |chat: &String, mode: SessionAccessMode, cx: &mut TestAppContext| {
        for page_loaded in [false, true] {
            assert_eq!(
                shown_and_sent(chat, page_loaded, cx),
                (mode, mode),
                "page loaded {page_loaded}"
            );
        }
    };
    comes_back(&used, SessionAccessMode::Ask, cx);
    for mode in [SessionAccessMode::Plan, SessionAccessMode::Auto] {
        rt.settings().set_chat_access(&session, mode, 300).unwrap();
        comes_back(&used, mode, cx);
    }
    rt.settings()
        .set_chat_draft_access(&used, "claude-code-sdk", SessionAccessMode::Ask, 400)
        .unwrap();
    comes_back(&used, SessionAccessMode::Ask, cx);
    rt.set_chat_access_mode(&pid, &used, None, SessionAccessMode::Plan)
        .unwrap();
    comes_back(&used, SessionAccessMode::Plan, cx);

    write(format!(
        "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
         VALUES('{pid}','{unused}','{pid}','{used}','{session}','turn-used','nativeFork',100)"
    ));
    comes_back(&unused, SessionAccessMode::Ask, cx);
}

#[gpui::test]
fn the_chats_model_and_effort_are_shown_and_sent_after_a_restart(cx: &mut TestAppContext) {
    let guard = TempDirGuard::new("model-restart");
    let (pid, chats) = {
        let rt = guard.open_runtime();
        let repo = guard.0.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
        let chats = [
            (Some("changed"), ("changed", Some("high"))),
            (None, ("started", None)),
        ]
        .map(|(changed, expected)| {
            let chat = rt.create_chat(&pid).unwrap();
            let revision = rt.load_chat_page(&pid, &chat).unwrap().projection_revision;
            let session_id = start_session(
                &mut rt.database().write_connection().unwrap(),
                StartSessionCommand {
                    project_id: SageProjectId::parse(&pid).unwrap(),
                    chat_id: SageChatId::parse(&chat).unwrap(),
                    expected_projection_revision: revision,
                    client_intent_id: ClientIntentId::new(),
                    binding_id: BindingId::new("bindingId", "codex-app-server").unwrap(),
                    binding_digest: "a".repeat(64),
                    harness_version: None,
                    model_id: Some(ModelId::new("modelId", "started").unwrap()),
                    now_millis: 100,
                },
            )
            .unwrap()
            .session_id;
            for (id, value) in changed.map_or(vec![], |m| vec![("model", m), ("effort", "high")]) {
                let choice = ConfigMutation::Option {
                    config_id: ConfigId::new("configId", id).unwrap(),
                    value: ConfigValue::Select {
                        value: ConfigId::new("value", value).unwrap(),
                    },
                };
                record_session_config_choice(
                    &rt.database().write_connection().unwrap(),
                    &session_id,
                    &choice,
                    100,
                )
                .unwrap();
            }
            (chat, expected)
        });
        (pid, chats)
    };

    let rt = guard.open_runtime();
    rt.switch_project(&pid).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    for (chat, (model, effort)) in &chats {
        state.update(cx, |s, cx| {
            s.active_chat_id = None;
            s.chat_selections.clear();
            s.select_chat(chat.clone(), cx);
        });
        for page_loaded in [false, true] {
            state.update(cx, |s, cx| {
                if page_loaded {
                    s.chat_selections.clear();
                    s.select_chat(chat.clone(), cx);
                }
                let shown = s.selection_for_chat(chat);
                assert!(s.queue_prompt(chat, "next".into(), cx));
                let sent = s.queued_prompts_for(chat).last().unwrap();
                for (at, model_id, sent_effort) in [
                    ("shown", &shown.model_id, &shown.effort),
                    ("sent", &sent.model_id, &sent.effort),
                ] {
                    assert_eq!(
                        (model_id.as_deref(), sent_effort.as_deref()),
                        (Some(*model), *effort),
                        "{at}, page loaded {page_loaded}"
                    );
                }
                s.flush_pending_chat_loads(cx);
            });
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn every_saved_access_mode_is_shown_and_sent_after_a_restart(cx: &mut TestAppContext) {
    let guard = TempDirGuard::new("access-restart");
    let rt = guard.open_runtime();
    let harnesses: Vec<_> = [
        "claude-code-sdk",
        "antigravity-acp",
        "codex-app-server",
        "pi-rpc",
        "opencode-acp",
        "custom-acp",
    ]
    .into_iter()
    .map(|binding| {
        let mut harness = rt
            .harness_definitions()
            .into_iter()
            .find(|h| h.binding_id.as_deref() == Some(binding))
            .unwrap_or_else(|| {
                let mut custom = rt.harness_definitions().remove(0);
                custom.id = binding.into();
                custom.binding_id = Some(binding.into());
                custom
            });
        harness.install_state = "unavailable".into();
        harness.access_modes = sage_acp_core::admitted_modes(binding, true, Ok(()));
        harness
    })
    .collect();

    let mut saved = Vec::new();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    for harness in &harnesses {
        let repo = guard.0.join(&harness.id);
        fs::create_dir_all(&repo).unwrap();
        let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
        for mode in harness.access_modes.iter().map(|m| m.id) {
            let binding = harness.binding_id.clone().unwrap();
            let chat = rt.create_chat(&pid).unwrap();
            let session_id = start_session(
                &mut rt.database().write_connection().unwrap(),
                StartSessionCommand {
                    project_id: SageProjectId::parse(&pid).unwrap(),
                    chat_id: SageChatId::parse(&chat).unwrap(),
                    expected_projection_revision: rt
                        .load_chat_page(&pid, &chat)
                        .unwrap()
                        .projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    binding_id: BindingId::new("bindingId", &binding).unwrap(),
                    binding_digest: "a".repeat(64),
                    harness_version: None,
                    model_id: None,
                    now_millis: 100,
                },
            )
            .unwrap()
            .session_id;
            state.update(cx, |s, cx| {
                s.reload_bootstrap();
                s.harnesses = harnesses.clone();
                s.select_chat(chat.clone(), cx);
                s.select_access_mode_for_chat(&chat, Some(mode), cx);
            });
            cx.run_until_parked();
            saved.push((pid.clone(), chat, session_id, binding, mode));
        }
    }
    drop(state);
    drop(rt);

    let rt = guard.open_runtime();
    let mut lost = Vec::new();
    for (pid, chat, session_id, binding, mode) in &saved {
        rt.switch_project(pid).unwrap();
        rt.persist_active_chat_id(pid, chat);
        let saved_by = Instant::now() + Duration::from_secs(10);
        while rt.bootstrap().unwrap().active_tab_id.as_ref() != Some(chat) {
            assert!(Instant::now() < saved_by, "the open chat was never saved");
            std::thread::yield_now();
        }
        let owner = RuntimeOwner {
            project_id: SageProjectId::parse(pid).unwrap(),
            chat_id: SageChatId::parse(chat).unwrap(),
            session_id: session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        };
        assert_eq!(
            rt.resolve_harness_turn_access(&owner),
            Some((*mode, sage_acp_core::session_mode(binding, *mode)))
        );
        let unopened = cx.new(|_| WorkbenchState::new(rt.clone()));
        unopened.update(cx, |s, cx| {
            s.harnesses = harnesses.clone();
            s.active_chat_id = None;
            s.chat_selections.clear();
            let _ = s.dispatch_prompt_to_chat(Some(chat.clone()), "next".into(), false, cx);
            let sent = s.effective_access_mode_for(chat, false);
            if sent != *mode {
                lost.push(format!(
                    "{binding} {mode:?}: sent {sent:?} before it was opened"
                ));
            }
        });
        for restored_at_startup in [true, false] {
            if restored_at_startup && binding == "custom-acp" {
                continue;
            }
            let state = cx.new(|_| WorkbenchState::new(rt.clone()));
            state.update(cx, |s, cx| {
                s.harnesses = harnesses.clone();
                if !restored_at_startup {
                    s.active_chat_id = None;
                    s.chat_selections.clear();
                    s.select_chat(chat.clone(), cx);
                }
            });
            for page_loaded in [false, true] {
                state.update(cx, |s, cx| {
                    assert!(s.queue_prompt(chat, "next".into(), cx));
                    let sent = s.queued_prompts_for(chat).last().unwrap().access_mode;
                    let shown = s.effective_access_mode_for(chat, false);
                    if (shown, sent) != (*mode, *mode) {
                        lost.push(format!("{binding} {mode:?}: shown {shown:?}, sent {sent:?}, at startup {restored_at_startup}, page loaded {page_loaded}"));
                    }
                });
                if !page_loaded {
                    state.update(cx, |s, cx| s.flush_pending_chat_loads(cx));
                    cx.run_until_parked();
                    assert!(state.read_with(cx, |s, _| s.chat_pages.contains_key(chat)));
                }
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
