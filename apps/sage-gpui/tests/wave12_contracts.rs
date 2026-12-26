//! Wave 12 contract tests (S-84, S-85, S-86, S-87, S-88, S-90).
//!
//! Contracts locked in:
//! 1. S-84: Scroll-offset compensation keeps the viewport anchored on both top-prepend and
//!    top-eviction (`compute_scroll_offset_after_top_change`), and deferred bottom-append +
//!    top-evict trims cleanly without losing older cursors.
//! 2. S-85: Exceeding `MAX_UNLOADED_NEWER_CURSORS` sets `newer_history_truncated` with zero
//!    silent gap; failed fetch applies backoff until cleared/elapsed; live prompt send or new
//!    streaming turn triggers re-attachment to live newest page.
//! 3. S-86: Unmounted/collapsed Markdown items are counted by the exact `gpui-base`
//!    `TextViewState` parser with a bounded cache, and `RenderedFindRegistry::register_view`
//!    prunes dead item keys.
//! 4. S-87: Normal Sage close recovery (`sage_closed()`) projects `RailSessionStatus::Interrupted`
//!    (neutral, not red `Failed`), while a harness crash (`harnessExited`) stays `Failed`.
//! 5. S-88: Lowering access mode on a split chat from project B while project A is active stores
//!    the live grant under project B (never falling back to active project A).

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};
use gpui_component::text::TextViewState;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageTurnId,
};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{AcpChatPage, TurnProjection, load_chat_status};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport};
use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectionScope};
use sage_gpui::agent::{
    EarlierTurnsState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES, MAX_FIND_PARSE_CACHE,
    MAX_UNLOADED_NEWER_CURSORS, RenderedFindRegistry, UnmountedFindParseCache,
    compute_scroll_offset_after_top_change, should_reattach_live_for_activity,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{
    AGENT_RIGHT_PANE_MIN_PX, AgentRightPaneMode, WorkbenchState, resolve_agent_layout,
    resolve_agent_right_pane_mode,
};
use sage_ui_model::{RailSessionStatus, project_chat_page, project_chat_rail_status};
use uuid::Uuid;

fn open_temp_runtime(tag: &str) -> (PathBuf, BackendRuntime) {
    let dir = std::env::temp_dir().join(format!("sage-w12-{tag}-{}", Uuid::new_v4()));
    let profile = dir.join("profile");
    fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    (dir, rt)
}

fn test_harness(id: &str, name: &str, binding_id: &str, brand: HarnessBrand) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: "available".into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(binding_id.into()),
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

fn synthetic_page(
    template: &AcpChatPage,
    sid: &SageAgentSessionId,
    idx: u64,
    next_cur: Option<&str>,
) -> AcpChatPage {
    let turn = TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: SageTurnId::parse(format!("turn-{idx}")).unwrap(),
        session_id: sid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1000 - idx,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: (1000 - idx) as i64 * 1000,
        updated_at: (1000 - idx) as i64 * 1000,
        terminal_at: Some((1000 - idx) as i64 * 1000),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::default(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    let mut page = template.clone();
    page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
    page.next_cursor = next_cur.map(|c| PageCursor::new("cursor", c).unwrap());
    page
}

#[test]
fn s84_s85_scroll_compensation_truncation_backoff_and_live_reattach() {
    // S-84: Exact scroll offset compensation for top-prepend, top-eviction, and clamping.
    for (prev_max, new_max, prev_off, want) in [
        (2000.0, 2600.0, -300.0, -900.0), // top prepend (+600px) shifts offset down by 600px
        (2600.0, 2000.0, -2400.0, -1800.0), // top evict (-600px) shifts offset up by 600px
        (1000.0, 400.0, -200.0, 0.0),     // top evict clamping at top (0.0)
        (1000.0, 1200.0, -1000.0, -1200.0), // anchored at bottom stays at bottom
    ] {
        assert_eq!(
            compute_scroll_offset_after_top_change(prev_max, new_max, prev_off),
            want
        );
    }

    // S-85(a): Exceeding MAX_UNLOADED_NEWER_CURSORS sets newer_history_truncated instead of
    // silently dropping the newest cursor, and reattach_live_newest resets cleanly with no gap.
    let (dir, rt) = open_temp_runtime("s85");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid = rt.create_chat(&pid).unwrap();
    let template = rt.load_chat_page(&pid, &cid).unwrap();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();

    let mut state = EarlierTurnsState::default();
    let total_pages = (MAX_EARLIER_WINDOW_PAGES + MAX_UNLOADED_NEWER_CURSORS + 2) as u64;
    for i in 1..=total_pages {
        let req = PageCursor::new("cursor", format!("c-{i}")).unwrap();
        let next = format!("c-{}", i + 1);
        let page = synthetic_page(&template, &sid, i, Some(&next));
        let vm = project_chat_page(&page);
        state.push_older_page(req, page, vm, true);
    }
    assert!(state.newer_history_truncated);
    assert!(state.unloaded_newer_cursors.is_empty());
    assert!(state.has_newer_unloaded());
    state.reattach_live_newest(true);
    assert!(state.pages.is_empty());
    assert!(!state.has_newer_unloaded());

    // S-85(b): Failed fetch backoff blocks auto-retry until elapsed or manually cleared.
    let t0 = Instant::now();
    assert!(state.can_auto_load_older(t0));
    state.record_load_older_error("Couldn't load earlier turns".into(), t0);
    assert!(!state.can_auto_load_older(t0 + Duration::from_secs(1)));
    assert!(state.can_auto_load_older(t0 + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS)));
    state.clear_load_older_error();
    assert!(state.can_auto_load_older(t0));

    // S-85(c): Sending a prompt or starting a new streaming turn re-attaches when newest_unloaded.
    assert!(!should_reattach_live_for_activity(
        false,
        false,
        true,
        Some("t1"),
        Some("t2"),
        true
    ));
    assert!(should_reattach_live_for_activity(
        true,
        false,
        true,
        Some("t1"),
        Some("t1"),
        false
    ));
    assert!(should_reattach_live_for_activity(
        true,
        false,
        false,
        Some("t1"),
        Some("t2"),
        true
    ));
    assert!(!should_reattach_live_for_activity(
        true,
        false,
        false,
        Some("t1"),
        Some("t1"),
        true
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn s86_find_counts_unmounted_markdown_via_text_view_state_and_prunes_dead_keys(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);

    // Part A: Unmounted/collapsed Markdown item is parsed with the exact gpui-base TextViewState
    // parser (so syntax markers like `**` are stripped and match rendered text).
    let mut cache = UnmountedFindParseCache::default();
    let counts = cx.update(|cx| {
        cache.begin_pass();
        cache.count_unmounted_markdown_matches(
            "collapsed-item-1",
            1,
            "Check **needle** and `needle` in collapsed turn.",
            "needle",
            scope,
            cx,
        )
    });
    assert_eq!(counts, vec![(0, 2)]);
    let syntax_counts = cx.update(|cx| {
        cache.begin_pass();
        cache.count_unmounted_markdown_matches(
            "collapsed-item-1",
            1,
            "Check **needle** and `needle` in collapsed turn.",
            "**needle**",
            scope,
            cx,
        )
    });
    assert!(
        syntax_counts.is_empty(),
        "raw markdown syntax must not match rendered text"
    );

    // Bounded cache never exceeds MAX_FIND_PARSE_CACHE across passes.
    cx.update(|cx| {
        for idx in 0..(MAX_FIND_PARSE_CACHE + 10) {
            cache.begin_pass();
            let _ = cache.count_unmounted_markdown_matches(
                &format!("item-{idx}"),
                1,
                "hello world",
                "hello",
                scope,
                cx,
            );
        }
    });
    assert!(cache.len() <= MAX_FIND_PARSE_CACHE);

    // Part B: RenderedFindRegistry automatically prunes dead item keys during periodic registrations.
    cx.update(|cx| {
        RenderedFindRegistry::clear_scope(scope, cx);
        let dropped = cx.new(|cx| TextViewState::markdown("ephemeral", cx));
        let weak_dead = dropped.downgrade();
        RenderedFindRegistry::register_view(scope, "dead-item", 0, weak_dead, false, cx);
        assert_eq!(RenderedFindRegistry::scope_entry_count(scope, cx), 1);
        drop(dropped);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let alive = cx.new(|cx| TextViewState::markdown("live", cx));
        for _ in 0..64 {
            RenderedFindRegistry::register_view(
                scope,
                "live-item",
                0,
                alive.downgrade(),
                false,
                cx,
            );
        }
        assert_eq!(
            RenderedFindRegistry::scope_entry_count(scope, cx),
            1,
            "dead item key must be pruned automatically from the scope"
        );
        assert!(RenderedFindRegistry::views_for_item(scope, "dead-item", cx).is_empty());
        assert_eq!(
            RenderedFindRegistry::views_for_item(scope, "live-item", cx).len(),
            1
        );
        drop(alive);
        RenderedFindRegistry::clear_scope(scope, cx);
    });
}

#[test]
fn s87_sage_close_recovery_projects_neutral_interrupted_while_crash_stays_failed() {
    let (dir, rt) = open_temp_runtime("s87");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let pid = rt.create_project(&repo).unwrap().project.unwrap().id;
    let cid_quit = rt.create_chat(&pid).unwrap();
    let cid_crash = rt.create_chat(&pid).unwrap();

    {
        let conn = rt.engine().database().connection();
        for (cid, sid, tid, kind, msg) in [
            (
                &cid_quit,
                "sess-quit",
                "turn-quit",
                "appClosed",
                "Sage closed before this turn finished",
            ),
            (
                &cid_crash,
                "sess-crash",
                "turn-crash",
                "harnessExited",
                "harness process exited with code 137",
            ),
        ] {
            let hex64 = "0".repeat(64);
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
            conn.execute(
                "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,created_at)
                 VALUES(?1,?2,?3,?4,1,?5,?6,2000)",
                [pid.as_str(), cid.as_str(), sid, tid, kind, msg],
            )
            .unwrap();
        }
    }

    let conn = rt.engine().database().connection();
    let quit_status = load_chat_status(
        &conn,
        SageProjectId::parse(&pid).unwrap(),
        SageChatId::parse(&cid_quit).unwrap(),
        None,
    )
    .unwrap();
    let quit_rail = project_chat_rail_status(quit_status.latest_turn.as_ref());
    assert_eq!(quit_rail.status, RailSessionStatus::Interrupted);
    assert_eq!(quit_rail.label, "Interrupted");

    let crash_status = load_chat_status(
        &conn,
        SageProjectId::parse(&pid).unwrap(),
        SageChatId::parse(&cid_crash).unwrap(),
        None,
    )
    .unwrap();
    let crash_rail = project_chat_rail_status(crash_status.latest_turn.as_ref());
    assert_eq!(crash_rail.status, RailSessionStatus::Failed);
    assert_eq!(crash_rail.label, "Failed");
    drop(conn);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn s88_split_chat_from_other_project_stores_access_grant_under_its_own_project(
    cx: &mut TestAppContext,
) {
    let (dir, rt) = open_temp_runtime("s88");
    let repo_a = dir.join("repo-a");
    let repo_b = dir.join("repo-b");
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();
    let pid_a = rt.create_project(&repo_a).unwrap().project.unwrap().id;
    let pid_b = rt.create_project(&repo_b).unwrap().project.unwrap().id;
    let cid_a = rt.create_chat(&pid_a).unwrap();
    let cid_b = rt.create_chat(&pid_b).unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        // Active project is A, while cid_b belongs to project B (e.g. opened in a split pane).
        s.select_chat_in_project(&pid_a, cid_a.clone(), cx);
        s.harnesses = vec![test_harness(
            "claude",
            "Claude Code",
            "claude-acp",
            HarnessBrand::Claude,
        )];
        assert_eq!(
            s.strict_project_id_for_chat(&cid_b).as_deref(),
            Some(pid_b.as_str())
        );
        assert_eq!(s.strict_project_id_for_chat("unknown-chat-id"), None);
        s.select_harness_for_chat(&cid_b, "claude".into(), cx);
        s.select_access_mode_for_chat(&cid_b, Some(SessionAccessMode::ReadOnly), cx);
    });

    let owner_b = RuntimeOwner {
        project_id: SageProjectId::parse(&pid_b).unwrap(),
        chat_id: SageChatId::parse(&cid_b).unwrap(),
        session_id: SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let owner_wrong_a = RuntimeOwner {
        project_id: SageProjectId::parse(&pid_a).unwrap(),
        chat_id: SageChatId::parse(&cid_b).unwrap(),
        session_id: SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    // Immediately (synchronously, before background DB persistence runs) the live in-memory grant
    // is stored under project B and NOT under active project A.
    assert_eq!(
        rt.resolve_harness_turn_access(&owner_b).map(|(m, _)| m),
        Some(SessionAccessMode::ReadOnly)
    );
    assert_eq!(rt.resolve_harness_turn_access(&owner_wrong_a), None);
    cx.run_until_parked();

    // S-90/S-99: Split-pane layout shrinks right pane inline down to AGENT_RIGHT_PANE_MIN_PX
    // (280px) while two 420px chats fit, and temporarily collapses split to 1 chat + Inline
    // right pane below that width instead of overlaying either chat transcript.
    assert!(matches!(
        resolve_agent_right_pane_mode(1420.0, 248.0, 6.0, true, false, true, 420.0),
        AgentRightPaneMode::Inline { width } if (AGENT_RIGHT_PANE_MIN_PX..360.0).contains(&width)
    ));
    let collapsed = resolve_agent_layout(1360.0, 248.0, 6.0, true, false, true, 420.0);
    assert!(!collapsed.show_split);
    assert!(matches!(
        collapsed.right_mode,
        AgentRightPaneMode::Inline { .. }
    ));
    let _ = fs::remove_dir_all(&dir);
}
