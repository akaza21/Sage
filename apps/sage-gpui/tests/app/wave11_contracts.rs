//! Wave 11 black-box contract tests:
//! 1. S-57: Lowering a chat's access mode via `WorkbenchState::select_access_mode_for_chat` pushes
//!    the lowered mode to the runtime so harness-started follow-up turns observe it immediately.
//! 2. S-76: `Ctrl+N` (`create_projectless_new_chat`) reusing an active empty private draft always
//!    resets its harness back to Settings Default Agent.
//! 3. S-69: Window placement restores normal/maximized bounds clamped to visible monitors and
//!    never persists minimized state.
//! 4. S-61: `EarlierTurnsState` sliding window loads arbitrary history depth (>10 pages) while
//!    staying bounded to `MAX_EARLIER_WINDOW_PAGES` and reloading newer pages on scroll-down.
//! 5. S-72: `TerminalTabRegistry` exposes other projects' tabs, reaps idle/exited background
//!    terminals, and evicts an idle background terminal when the global cap is hit.

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, Bounds, TestAppContext, WindowBounds, point, px, size};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageTurnId,
};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{AcpChatPage, TurnProjection};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport};
use sage_gpui::agent::{EarlierTurnsState, MAX_EARLIER_WINDOW_PAGES};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::window_placement::{
    DisplayRect, placement_from_window_bounds, resolve_startup_window_placement,
};
use sage_gpui::state::WorkbenchState;
use sage_gpui::terminal::{
    MAX_TERMINAL_TABS, TerminalCapacityError, TerminalProjectAuthority, TerminalTabRegistry,
};
use sage_ui_model::project_chat_page;
use sage_workbench_store::{NewChatDefaults, WindowPlacement};
use uuid::Uuid;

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

fn open_temp_runtime(tag: &str) -> (PathBuf, BackendRuntime) {
    let dir = std::env::temp_dir().join(format!("sage-w11-{tag}-{}", Uuid::new_v4()));
    let profile = dir.join("profile");
    fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    (dir, rt)
}

#[gpui::test]
fn s57_access_chip_pushes_lowered_mode_to_runtime_for_harness_turns(cx: &mut TestAppContext) {
    let (dir, rt) = open_temp_runtime("s57");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let snap = rt.create_project(&repo).expect("create project");
    let pid = snap.project.expect("active project").id;
    let cid = rt.create_chat(&pid).expect("create chat");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.harnesses = vec![test_harness(
            "claude",
            "Claude Code",
            "claude-acp",
            HarnessBrand::Claude,
        )];
        s.select_harness_for_chat(&cid, "claude".into(), cx);
        s.select_access_mode_for_chat(&cid, Some(SessionAccessMode::FullAccess), cx);
        // User lowers access mode via the composer access chip before a harness-started turn.
        s.select_access_mode_for_chat(&cid, Some(SessionAccessMode::ReadOnly), cx);
    });
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse(&pid).unwrap(),
        chat_id: SageChatId::parse(&cid).unwrap(),
        session_id: SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let resolved = rt
        .resolve_harness_turn_access(&owner)
        .expect("live access grant should be populated");
    assert_eq!(resolved.0, SessionAccessMode::ReadOnly);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn s76_ctrl_n_reusing_active_empty_draft_always_resets_to_default_agent(cx: &mut TestAppContext) {
    let (dir, rt) = open_temp_runtime("s76");
    rt.settings()
        .set_new_chat_defaults(NewChatDefaults {
            harness_id: Some("claude".into()),
            model_id: None,
            effort: None,
        })
        .unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.create_projectless_new_chat(cx);
        let cid = s.active_chat_id.clone().expect("active private draft");
        s.harnesses = vec![
            test_harness(
                "antigravity",
                "Antigravity",
                "antigravity-acp",
                HarnessBrand::Antigravity,
            ),
            test_harness("claude", "Claude Code", "claude-acp", HarnessBrand::Claude),
        ];
        // User switches the empty draft to another harness, then presses Ctrl+N again.
        s.select_harness_for_chat(&cid, "antigravity".into(), cx);
        assert_eq!(s.selected_harness_id.as_deref(), Some("antigravity"));
        s.create_projectless_new_chat(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(cid.as_str()));
        assert_eq!(s.selected_harness_id.as_deref(), Some("claude"));
        assert_eq!(
            s.selection_for_chat(&cid).harness_id.as_deref(),
            Some("claude")
        );
    });
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn s69_window_placement_restores_maximized_clamps_offscreen_and_skips_minimized() {
    let primary = DisplayRect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };
    let secondary = DisplayRect {
        x: 1920.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };
    // Maximized window on secondary monitor restores maximized on secondary monitor.
    let saved_max = WindowPlacement {
        x: 2000,
        y: 80,
        width: 1200,
        height: 800,
        maximized: true,
    };
    let (resolved, idx) =
        resolve_startup_window_placement(Some(saved_max), &[primary, secondary]).unwrap();
    assert_eq!(idx, 1);
    assert!(resolved.maximized);
    assert_eq!(
        (resolved.x, resolved.y, resolved.width, resolved.height),
        (2000, 80, 1200, 800)
    );

    // Disconnected monitor coordinates clamp back onto primary visible monitor.
    let (clamped, idx_primary) =
        resolve_startup_window_placement(Some(saved_max), &[primary]).unwrap();
    assert_eq!(idx_primary, 0);
    assert!(clamped.maximized);
    assert!(clamped.x >= 0 && clamped.x + clamped.width as i32 <= 1920);
    assert!(clamped.y >= 0 && clamped.y + clamped.height as i32 <= 1080);

    // Minimized window is never persisted.
    let wb = WindowBounds::Windowed(Bounds::new(
        point(px(100.0), px(100.0)),
        size(px(1200.0), px(800.0)),
    ));
    assert!(placement_from_window_bounds(wb, true).is_none());
    let normal = placement_from_window_bounds(wb, false).unwrap();
    assert!(!normal.maximized);
    let max_wb = WindowBounds::Maximized(Bounds::new(
        point(px(100.0), px(100.0)),
        size(px(1200.0), px(800.0)),
    ));
    assert!(
        placement_from_window_bounds(max_wb, false)
            .unwrap()
            .maximized
    );
}

#[test]
fn s61_sliding_window_loads_past_ten_pages_while_staying_bounded() {
    let (dir, rt) = open_temp_runtime("s61");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let snap = rt.create_project(&repo).expect("create project");
    let pid = snap.project.expect("active project").id;
    let cid = rt.create_chat(&pid).expect("create chat");
    let template = rt.load_chat_page(&pid, &cid).expect("load template page");
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();

    let make_page = |idx: u64, next_cur: Option<&str>| -> AcpChatPage {
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: SageTurnId::parse(format!("turn-{idx}")).unwrap(),
            session_id: sid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 100 - idx,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: (100 - idx) as i64 * 1000,
            updated_at: (100 - idx) as i64 * 1000,
            terminal_at: Some((100 - idx) as i64 * 1000),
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
    };

    let mut window = EarlierTurnsState::default();
    for i in 1..=14u64 {
        let req = PageCursor::new("cursor", format!("cur-{i}")).unwrap();
        let next_str = format!("cur-{}", i + 1);
        let page = make_page(i, Some(&next_str));
        let vm = project_chat_page(&page);
        window.push_older_page(req, page, vm, true);
        assert!(
            window.pages.len() <= MAX_EARLIER_WINDOW_PAGES,
            "sliding window must stay bounded at page {i}"
        );
    }
    // Past 10 pages, loading continues and never refuses; newest end was unloaded cleanly.
    assert!(window.newest_unloaded);
    assert!(!window.unloaded_newer_cursors.is_empty());
    assert_eq!(
        window.next_cursor.as_ref().map(PageCursor::as_str),
        Some("cur-15")
    );
    // Reloading newer page trims oldest and restores older cursor.
    let reload_cur = window.unloaded_newer_cursors.pop().unwrap();
    let reloaded = make_page(8, Some("cur-9"));
    let reloaded_vm = project_chat_page(&reloaded);
    window.push_reloaded_newer_page(reload_cur, reloaded, reloaded_vm, true);
    assert_eq!(window.pages.len(), MAX_EARLIER_WINDOW_PAGES);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn s83_live_quiet_background_terminals_survive_switch_and_cap_only_exited_reaped() {
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let mut reg = TerminalTabRegistry::new();
    let scope_a = auth.current_scope().unwrap();
    for _ in 0..4 {
        let p = reg.begin_spawn(&scope_a, None).unwrap();
        reg.complete_spawn(p.tab_id, &scope_a, &auth);
    }
    auth.sync_project(Some("proj-b"));
    let scope_b = auth.current_scope().unwrap();
    for _ in 0..4 {
        let p = reg.begin_spawn(&scope_b, None).unwrap();
        reg.complete_spawn(p.tab_id, &scope_b, &auth);
    }
    assert_eq!(reg.total_count(), MAX_TERMINAL_TABS);

    // Switch to proj-c: all 8 live background terminals survive (even when completely quiet)
    // and are exposed in other_project_tabs so the user chooses what to close at the cap.
    auth.sync_project(Some("proj-c"));
    assert_eq!(reg.reap_oldest_exited_background("proj-c"), None);
    assert_eq!(reg.total_count(), MAX_TERMINAL_TABS);
    assert_eq!(reg.other_project_tabs("proj-c").len(), 8);
    assert_eq!(
        reg.can_spawn_for("proj-c"),
        Err(TerminalCapacityError::GlobalLimit)
    );

    // At the global cap, only the oldest exited background tab is reaped; the newer exited tab
    // and all live background tabs remain open until closed (`S-105`).
    reg.mark_ended(1);
    reg.mark_ended(5);
    assert_eq!(reg.reap_oldest_exited_background("proj-c"), Some(1));
    assert_eq!(reg.total_count(), 7);
    assert!(reg.can_spawn_for("proj-c").is_ok());
    assert!(
        reg.other_project_tabs("proj-c")
            .iter()
            .any(|(id, _, _, ended)| *id == 5 && *ended)
    );
}
