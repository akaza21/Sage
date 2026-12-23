//! Black-box contract tests for semantic turn error classification and calm UI formatting.
//!
//! Contracts locked in:
//! 1. Parent-shutdown / stopped-by-Sage / user-cancelled turns classify as `Interrupted` with
//!    Sentence-case human titles (`"Interrupted when Sage closed"` / `"Stopped"`) and never raw
//!    lowercase technical strings, while preserving raw diagnostic text for `"Details"`.
//! 2. Auth (`AuthRequired` / 401 / expired token) and quota (`UsageLimit` / 429 with optional
//!    `resets_at_ms`) classify into `AuthRequired` and `RateLimited` with actionable hints.
//! 3. Process crashes, timeouts, protocol failures, and unknown errors classify as `Failure` with
//!    Sentence-case titles and preserve the exact raw diagnostic message in `details`.

use sage_acp_protocol::lifecycle::TurnTerminalReason;
use sage_acp_store::TurnTerminalReasonProjection;
use sage_gpui::agent::error_format::{
    TurnErrorSeverity, format_reset_countdown, format_turn_error,
};

fn reason(
    kind: TurnTerminalReason,
    message: Option<&str>,
    remediation: Option<&str>,
    resets_at_ms: Option<i64>,
) -> TurnTerminalReasonProjection {
    TurnTerminalReasonProjection {
        kind,
        message: message.map(str::to_owned),
        remediation: remediation.map(str::to_owned),
        resets_at_ms,
    }
}

#[test]
fn interrupted_and_cancelled_turns_classify_calmly_and_preserve_details() {
    // S-109: "Interrupted when Sage closed" is driven strictly by typed TurnTerminalReason::AppClosed,
    // never string-matching `Other` rows like "terminated by Sage" (which stay Failure to match sidebar).
    let app_closed = reason(
        TurnTerminalReason::AppClosed,
        Some("Sage closed before this turn finished"),
        None,
        None,
    );
    let out = format_turn_error(Some(&app_closed), None, false, 1_000_000);
    assert_eq!(out.severity, TurnErrorSeverity::Interrupted);
    assert_eq!(out.title, "Interrupted when Sage closed");
    assert_eq!(out.body, None);
    assert_eq!(
        out.details.as_deref(),
        Some("Sage closed before this turn finished")
    );
    assert!(!out.show_open_settings);

    let other_terminated = reason(
        TurnTerminalReason::Other,
        Some("harness process was terminated by Sage"),
        None,
        None,
    );
    let other_out = format_turn_error(Some(&other_terminated), None, false, 1_000_000);
    assert_eq!(other_out.severity, TurnErrorSeverity::Failure);

    let user_cancel = reason(TurnTerminalReason::CancelledByUser, None, None, None);
    let stopped = format_turn_error(Some(&user_cancel), None, true, 1_000_000);
    assert_eq!(stopped.severity, TurnErrorSeverity::Interrupted);
    assert_eq!(stopped.title, "Stopped");
    assert_eq!(stopped.body, None);

    let raw_cancelled = format_turn_error(None, Some("request cancelled by client"), false, 0);
    assert_eq!(raw_cancelled.severity, TurnErrorSeverity::Interrupted);
    assert_eq!(raw_cancelled.title, "Stopped");
    assert_eq!(
        raw_cancelled.details.as_deref(),
        Some("request cancelled by client")
    );
}

#[test]
fn auth_rate_limit_and_runtime_failures_classify_accurately() {
    let now_ms = 1_700_000_000_000_i64;

    // Auth required via structured reason and raw error text.
    for (proj, item) in [
        (
            Some(reason(
                TurnTerminalReason::AuthRequired,
                Some("oauth token expired"),
                None,
                None,
            )),
            None,
        ),
        (None, Some("HTTP 401 unauthorized: please sign in again")),
    ] {
        let out = format_turn_error(proj.as_ref(), item, false, now_ms);
        assert_eq!(out.severity, TurnErrorSeverity::AuthRequired);
        assert_eq!(out.title, "Sign-in required");
        assert!(out.show_open_settings);
        assert!(out.details.is_some());
    }

    // Rate limit with reset timestamp formats countdown cleanly.
    let quota = reason(
        TurnTerminalReason::UsageLimit,
        Some("429 too many requests"),
        None,
        Some(now_ms + 90 * 60 * 1_000),
    );
    let limited = format_turn_error(Some(&quota), None, false, now_ms);
    assert_eq!(limited.severity, TurnErrorSeverity::RateLimited);
    assert_eq!(limited.title, "Usage limit reached");
    assert_eq!(limited.body.as_deref(), Some("Resets in 1h 30m."));
    assert_eq!(limited.details.as_deref(), Some("429 too many requests"));
    assert_eq!(
        format_reset_countdown(now_ms + 30_000, now_ms),
        "Resets in less than a minute."
    );

    // Runtime crashes, timeouts, protocol failures, and unknown raw errors.
    let cases = [
        (
            TurnTerminalReason::HarnessExited,
            "harness process exited with code 137",
            "Agent process exited",
            "exit code 137",
            false,
        ),
        (
            TurnTerminalReason::Timeout,
            "harness process exceeded its shutdown deadline",
            "Request timed out",
            "too long",
            false,
        ),
        (
            TurnTerminalReason::ProtocolError,
            "harness process stream failed before a clean exit",
            "Connection interrupted",
            "stream ended",
            false,
        ),
        (
            TurnTerminalReason::RefusedVersion,
            "harness reported protocol version 0.1",
            "Unsupported harness version",
            "Settings",
            true,
        ),
        (
            TurnTerminalReason::Other,
            "PromptSendError { error: Operation(Recovery) }",
            "Turn couldn't finish",
            "unexpected error",
            false,
        ),
    ];
    for (kind, raw, expected_title, body_needle, expect_settings) in cases {
        let proj = reason(kind, Some(raw), None, None);
        let out = format_turn_error(Some(&proj), None, false, now_ms);
        assert_eq!(out.severity, TurnErrorSeverity::Failure);
        assert_eq!(out.title, expected_title);
        assert!(
            out.body.as_deref().is_some_and(|b| b.contains(body_needle)),
            "expected body to contain {body_needle:?}, got {:?}",
            out.body
        );
        assert_eq!(out.details.as_deref(), Some(raw));
        assert_eq!(out.show_open_settings, expect_settings);
    }
}

#[test]
fn rate_limit_classifier_shell_header_and_approval_copy_contracts() {
    use sage_acp_protocol::lifecycle::ServerRequestState;
    use sage_gpui::agent::{
        effective_shell_command_and_input, effective_shell_label, format_resolved_approval_summary,
        transcript_format::format_work_duration,
    };

    let now_ms = 1_750_000_000_000_i64;
    // 1. Whole-token HTTP 429 matching: "4290 tokens" / "1429" must NOT trigger rate limit.
    for (msg, expect_rate_limit) in [
        ("Used 4290 tokens in this turn", false),
        ("Request id 1429 timed out", false),
        ("HTTP 429 Too Many Requests", true),
        ("API returned status 429 from upstream", true),
        ("Server responded with (429)", true),
        ("Rate limit exceeded", true),
    ] {
        let proj = reason(TurnTerminalReason::Other, Some(msg), None, None);
        let out = format_turn_error(Some(&proj), None, false, now_ms);
        assert_eq!(
            out.title == "Usage limit reached",
            expect_rate_limit,
            "rate-limit classification mismatch for {msg:?}: got {:?}",
            out.title
        );
    }

    // 2. Shell row header and Input always show the same unescaped command (even with display_command).
    assert_eq!(
        effective_shell_label(
            None,
            r"git -C D:\\Sage log --oneline -3",
            Some("git -C . log --oneline -3")
        ),
        "git -C . log --oneline -3"
    );
    assert_eq!(
        effective_shell_label(None, r"git -C D:\\Sage log --oneline -3", None),
        r"git -C D:\Sage log --oneline -3"
    );
    let (hdr, inp) = effective_shell_command_and_input(
        Some(r"git -C D:\\Sage log --oneline -3"),
        r"git -C D:\\Sage log --oneline -3",
        Some("git -C . log --oneline -3"),
    );
    assert_eq!(hdr, r"git -C D:\Sage log --oneline -3");
    assert_eq!(inp.as_deref(), Some(hdr.as_ref()));
    // S-118: strip leading prompt marks so terminal glyph + command never renders two prompt marks.
    for (raw, want) in [
        ("$ git status", "git status"),
        ("> cargo test", "cargo test"),
        ("PS> Get-ChildItem", "Get-ChildItem"),
    ] {
        assert_eq!(effective_shell_label(None, raw, None), want);
        assert_eq!(
            sage_gpui::agent::transcript_format::format_shell_header_line(raw, false).0,
            want
        );
    }

    // 3. Approval history line uses plain words without protocol boilerplate.
    assert_eq!(
        format_resolved_approval_summary(
            ServerRequestState::ResolvedAllowed,
            "Permission request",
            Some("This command requires approval — Show last 3 commits"),
            None,
        ),
        "Allowed · Show last 3 commits"
    );

    // 4. V3 rounding sanity check (full collapsed vs expanded render_turn check runs in the GPUI test below).
    assert_eq!(format_work_duration(1_000, 43_795).as_deref(), Some("43s"));
    assert_eq!(format_work_duration(1_000, 13_400).as_deref(), Some("12s"));
    assert_eq!(format_work_duration(10_000, 10_500), None);
}

#[test]
fn s109_transcript_and_sidebar_agree_on_every_stopped_interrupted_or_failed_turn() {
    use sage_acp_protocol::lifecycle::TurnState;
    use sage_acp_store::TurnStatus;
    use sage_gpui::agent::error_format::format_turn_error_for_turn_state;
    use sage_ui_model::{RailSessionStatus, project_chat_rail_status};

    let cases = [
        // Failed turn whose raw error says "canceled" must stay Failure/Failed in BOTH surfaces.
        (
            TurnState::Failed,
            Some(TurnTerminalReason::Other),
            Some("upstream request canceled by host"),
            TurnErrorSeverity::Failure,
            RailSessionStatus::Failed,
        ),
        // Failed turn with typed CancelledByUser must NOT read red Failed in sidebar.
        (
            TurnState::Failed,
            Some(TurnTerminalReason::CancelledByUser),
            None,
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Idle,
        ),
        // Interrupted turn without AppClosed must read Interrupted in BOTH transcript and sidebar.
        (
            TurnState::Interrupted,
            None,
            None,
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Interrupted,
        ),
        // AppClosed maps to Interrupted in BOTH surfaces.
        (
            TurnState::Failed,
            Some(TurnTerminalReason::AppClosed),
            Some("Sage closed"),
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Interrupted,
        ),
    ];
    for (state, kind, msg, want_sev, want_rail) in cases {
        let proj = kind.map(|k| reason(k, msg, None, None));
        let banner = format_turn_error_for_turn_state(Some(state), proj.as_ref(), msg, 1_000, None);
        let rail = project_chat_rail_status(Some(&TurnStatus {
            state,
            updated_at: 2_000,
            created_at: 1_000,
            terminal_at: Some(2_000),
            sign_in: false,
            background: false,
            interrupted_on_close: kind == Some(TurnTerminalReason::AppClosed),
            terminal_reason: kind,
        }));
        assert_eq!(
            (banner.severity, rail.status),
            (want_sev, want_rail),
            "mismatch for state={state:?} kind={kind:?} msg={msg:?}"
        );
    }
}

#[gpui::test]
fn v3_render_turn_keeps_consistent_duration_collapsed_expanded_and_on_updated_at_bump(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use sage_acp_protocol::contract::{
        BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId,
        SageTurnId,
    };
    use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
    use sage_acp_store::{
        ItemContent, ItemOrigin, ItemProjection, TextRole, ToolPresentation, TurnProjection,
    };
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{LoadedChat, WorkbenchState};
    use sage_ui_model::ChatViewModelCache;

    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-v3-rt-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    let base_page = rt.load_chat_page(&proj.id, &chat_id).unwrap();
    let (pid, cid) = (base_page.project_id.clone(), base_page.chat_id.clone());
    let sid = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let tid = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();

    let build_loaded = |updated_at: i64| {
        let mut page = base_page.clone();
        let mk_item =
            |ordinal: u64, created_at: i64, tool_state: Option<ToolState>, content: ItemContent| {
                ItemProjection {
                    id: SageItemId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
                    project_id: pid.clone(),
                    chat_id: cid.clone(),
                    session_id: sid.clone(),
                    turn_id: tid.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    tool_state,
                    revision: EntityRevision::new(1).unwrap(),
                    created_at,
                    updated_at: 43_200,
                    terminal_at: Some(43_200),
                    content,
                }
            };
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: tid.clone(),
            session_id: sid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1_000,
            updated_at,
            terminal_at: None,
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new(
                "items",
                vec![
                    mk_item(
                        1,
                        1_000,
                        Some(ToolState::Completed),
                        ItemContent::ToolCall {
                            presentation: ToolPresentation::Edit {
                                label: SafeText::new("l", "Edited src/lib.rs").unwrap(),
                                resources: BoundedVec::default(),
                                additions: Some(1),
                                deletions: Some(0),
                                preview_hunk: None,
                            },
                            input_summary: None,
                            output_summary: None,
                        },
                    ),
                    mk_item(
                        2,
                        43_000,
                        None,
                        ItemContent::Text {
                            role: TextRole::Assistant,
                            text: SafeText::new("t", "Done.").unwrap(),
                            phase: None,
                        },
                    ),
                ],
            )
            .unwrap(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        };
        page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
        let mut cache = ChatViewModelCache::new();
        let view = cache.apply_page(&page).clone();
        LoadedChat { page, cache, view }
    };

    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    let st_win = state.clone();
    let (_wb, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    let draw_twice = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            vcx.run_until_parked();
        }
    };
    draw_twice(vcx);
    state.update(vcx, |s, cx| {
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.chat_pages.insert(chat_id.clone(), build_loaded(44_900));
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    draw_twice(vcx);

    let closed_sel = "turn-work-hdr:closed:Worked for 42s · 1 action";
    let hdr_bounds = vcx
        .debug_bounds(closed_sel)
        .expect("V3: render_turn collapsed header must show max-item 42s duration");
    vcx.simulate_click(hdr_bounds.center(), gpui::Modifiers::none());
    draw_twice(vcx);
    let open_sel = "turn-work-hdr:open:Worked for 42s · 1 action";
    assert!(
        vcx.debug_bounds(open_sel).is_some(),
        "V3: expanded turn header must show the exact same 42s duration"
    );

    // Bump updated_at much later while terminal_at remains None: rendered duration must NOT drift.
    state.update(vcx, |s, cx| {
        s.chat_pages.insert(chat_id.clone(), build_loaded(99_900));
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds(open_sel).is_some(),
        "V3: later updated_at bump must not drift rendered Worked for label"
    );

    // P2-6: send failure surfaces a persistent send-error banner above the composer.
    state.update(vcx, |s, cx| {
        s.last_send_errors.insert(
            chat_id.clone(),
            "Send failed: The harness session had to reset before sending.".into(),
        );
        cx.notify();
    });
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("send-error-banner-primary").is_some(),
        "P2-6: send failure must paint persistent send-error-banner-primary banner"
    );

    // P3-11: targeted set_active_tab_id must NEVER delete chat_tabs rows.
    use sage_workbench_store::WorkbenchStore as _;
    let (db_check, rt_check) = state.read_with(vcx, |s, _| {
        (s.runtime.database().clone(), s.runtime.clone())
    });
    db_check
        .set_active_tab_id(&proj.id, &chat_id)
        .expect("set_active_tab_id succeeds");
    let snap = rt_check.bootstrap().expect("bootstrap succeeds");
    assert!(
        snap.projects
            .iter()
            .flat_map(|p| p.rail_chats.iter())
            .any(|c| c.id == chat_id),
        "P3-11/FF2: set_active_tab_id must preserve chat_tabs rows so title generation succeeds"
    );

    // EE7b / P2-4: drive REAL select_chat through an artificially delayed store load (no manual
    // active_chat_id / chat_pages.remove): <300ms hidden -> >=300ms skeleton -> >=8s Slow + Retry
    // -> release delay loads page; reload_chat_page on a loaded chat keeps transcript mounted;
    // failed load renders distinct error card with Retry.
    let chat_delayed = rt_check.create_chat(&proj.id).expect("delayed chat");
    rt_check.set_chat_page_load_delay(Some(std::time::Duration::from_secs(10)));
    state.update(vcx, |s, cx| s.select_chat(chat_delayed.clone(), cx));
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-loading-skeleton").is_none(),
        "P2-4 / Done #1: delayed select_chat under 300 ms must NOT flash skeleton"
    );
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(310));
    vcx.run_until_parked();
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-loading-skeleton").is_some()
            && vcx.debug_bounds("chat-loading-skeleton-slow").is_none()
            && vcx.debug_bounds("chat-loading-skeleton-retry").is_none(),
        "P2-4: delayed select_chat >= 300 ms must show skeleton without Slow/Retry yet"
    );
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(8));
    vcx.run_until_parked();
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-loading-skeleton-slow").is_some()
            && vcx.debug_bounds("chat-loading-skeleton-retry").is_some(),
        "P2-4: delayed select_chat >= 8 s must show Slow text and Retry button"
    );
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    vcx.run_until_parked();
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-loading-skeleton").is_none()
            && state.read_with(vcx, |s, _| s.chat_pages.contains_key(&chat_delayed)),
        "P2-4: once delayed load finishes, skeleton clears and real page renders"
    );
    // P2-4 / Done #2: refreshing an already-loaded chat while delayed keeps transcript mounted.
    state.update(vcx, |s, cx| s.reload_chat_page(&proj.id, &chat_delayed, cx));
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    vcx.run_until_parked();
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-loading-skeleton").is_none()
            && vcx.debug_bounds("chat-load-error").is_none()
            && state.read_with(vcx, |s, _| s.chat_pages.contains_key(&chat_delayed)),
        "P2-4 / Done #2: refreshing a loaded chat keeps transcript mounted without blanking"
    );
    rt_check.set_chat_page_load_delay(None);
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(10));
    vcx.run_until_parked();
    state.update(vcx, |s, cx| {
        s.active_chat_id = Some("unloaded-chat-ee7b".into());
        s.reload_chat_page(&proj.id, "unloaded-chat-ee7b", cx);
        cx.notify();
    });
    vcx.run_until_parked();
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("chat-load-error").is_some()
            && vcx.debug_bounds("chat-loading-skeleton").is_none(),
        "P2-4 / Done #3: failed chat load must render error card with Retry, never stuck skeleton"
    );

    // EE7b rules 2, 3, 8, 13: DelayedStatus thresholds, palette-derived voice highlight, progress toast lifecycle.
    assert_eq!(
        sage_gpui::loading::DelayedStatus::phase(std::time::Duration::from_millis(299)),
        sage_gpui::loading::DelayedPhase::Hidden
    );
    assert_eq!(
        sage_gpui::loading::DelayedStatus::phase(std::time::Duration::from_millis(300)),
        sage_gpui::loading::DelayedPhase::Active
    );
    assert_eq!(
        sage_gpui::loading::DelayedStatus::phase(std::time::Duration::from_secs(8)),
        sage_gpui::loading::DelayedPhase::Slow
    );
    for theme in [
        sage_workbench_store::UiTheme::Dark,
        sage_workbench_store::UiTheme::Light,
    ] {
        let pal = state.update(vcx, |s, _| {
            s.theme = theme;
            s.palette()
        });
        assert_eq!(
            sage_gpui::agent::voice_active_word_color(&pal),
            pal.accent_text
        );
    }
    state.update(vcx, |s, cx| {
        let tid = s.push_progress_toast("Refreshing harnesses…", cx);
        assert!(s.toasts.iter().any(|t| t.id == tid && t.in_progress));
        s.finish_progress_toast(tid, "Harnesses updated.", false, cx);
        assert!(
            s.toasts
                .iter()
                .any(|t| t.id == tid && !t.in_progress && t.message == "Harnesses updated.")
        );
    });
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn w56_sweep_error_search_palette_layout_and_scoped_tabs_contracts(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use sage_gpui::shell::commands::{CommandId, filter_commands_for_mode};

    // S-028: Pi credential lock contention classifies calmly with plain guidance.
    let lock_err = reason(
        TurnTerminalReason::Other,
        Some("Error: Lock file is already being held at auth.json.lock"),
        None,
        None,
    );
    let formatted = format_turn_error(Some(&lock_err), None, false, 0);
    assert_eq!(formatted.title, "Sign-in credentials are busy");
    assert!(formatted.body.as_deref().unwrap_or("").contains("Retry"));

    // S-023: Command palette hides redundant mode switch and advertises its own shortcut.
    let agent_cmds =
        filter_commands_for_mode("", Some(sage_domain::chat::WorkbenchWindowMode::Agent));
    assert!(!agent_cmds.iter().any(|c| c.id == CommandId::SwitchToAgent));
    assert!(
        agent_cmds
            .iter()
            .any(|c| c.id == CommandId::SwitchToEditor && c.shortcut.ends_with("+3"))
    );
    let editor_cmds =
        filter_commands_for_mode("", Some(sage_domain::chat::WorkbenchWindowMode::Editor));
    assert!(
        !editor_cmds
            .iter()
            .any(|c| c.id == CommandId::SwitchToEditor)
    );
    assert!(
        editor_cmds
            .iter()
            .any(|c| c.id == CommandId::SwitchToAgent && c.shortcut.ends_with("+2"))
    );
    assert!(
        !editor_cmds
            .iter()
            .any(|c| matches!(c.id, CommandId::NewChat | CommandId::ToggleRightPane)),
        "S-023: Agent-only commands must be hidden in Editor mode"
    );

    // S-020 / W56-P3-9 / N-015: Workspace search respects .gitignore (no hardcoded dist skip),
    // skips binary files, matches case-insensitively, and centers long-line previews on the match.
    let base = std::env::temp_dir().join(format!("sage-w56-sweep-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    let ws = base.join("ws");
    std::fs::create_dir_all(ws.join("dist")).unwrap();
    std::fs::create_dir_all(ws.join("target")).unwrap();
    std::fs::write(ws.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(
        ws.join("src.rs"),
        format!("{}pub fn NeedleToken() {{}}\n", "a".repeat(260)),
    )
    .unwrap();
    std::fs::write(ws.join("blob.bin"), b"\0\x01NeedleToken\0").unwrap();
    std::fs::write(ws.join("dist").join("out.js"), "NeedleToken\n").unwrap();
    std::fs::write(ws.join("target").join("gen.rs"), "NeedleToken\n").unwrap();
    let rt = sage_gpui::runtime::BackendRuntime::open_in(profile).expect("open runtime");
    let snap = rt.create_project(&ws).expect("create project");
    let proj_id = snap.project.as_ref().expect("active project").id.clone();
    let (hits, _) = rt
        .search_workspace(
            &proj_id,
            "needletoken",
            &Default::default(),
            &Default::default(),
        )
        .expect("search");
    let paths: Vec<_> = hits
        .iter()
        .map(|h| h.resource.relative_path.as_str())
        .collect();
    assert!(
        paths.contains(&"src.rs")
            && paths.contains(&"dist/out.js")
            && !paths.contains(&"target/gen.rs")
            && !paths.contains(&"blob.bin"),
        "W56-P3-9: search must honor .gitignore without hardcoded dist skip, got {paths:?}"
    );
    let src_hit = hits
        .iter()
        .find(|h| h.resource.relative_path == "src.rs")
        .unwrap();
    assert!(
        src_hit.preview.contains("NeedleToken"),
        "N-015: long-line search preview must center around match, got {:?}",
        src_hit.preview
    );

    // S-030 & N-001: Non-browser right-pane tabs scope per chat while browser tabs stay global
    // and returning from a project-less chat restores the active browser tab without a New tab.
    let chat_a = rt.create_chat(&proj_id).unwrap();
    let chat_b = rt.create_chat(&proj_id).unwrap();
    // N-003: creating >15 chats truncates the initial rail; "Show more" widens it through
    // the same bootstrap query path.
    for _ in 0..16 {
        let _ = rt.create_chat(&proj_id).unwrap();
    }
    let boot = rt.bootstrap().unwrap();
    let proj_item = boot.projects.iter().find(|p| p.id == proj_id).unwrap();
    assert!(
        proj_item.rail_chats_truncated,
        "N-003: >15 project chats must report rail_chats_truncated"
    );
    rt.expand_project_rail(&proj_id, 60);
    let boot = rt.bootstrap().unwrap();
    let expanded = boot.projects.iter().find(|p| p.id == proj_id).unwrap();
    assert!(
        expanded.rail_chats.len() >= 18 && !expanded.rail_chats_truncated,
        "N-003: an expanded rail must reach past the initial cap, got {}",
        expanded.rail_chats.len()
    );
    let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.select_chat(chat_a.clone(), cx);
        s.open_right_pane_lens(sage_gpui::state::RightPaneLens::Files, cx);
        let browser_tab = sage_gpui::state::RightPaneLens::Browser(
            s.open_new_browser_tab(None, cx).expect("browser tab"),
        );
        assert!(
            s.right_pane_tabs
                .contains(&sage_gpui::state::RightPaneLens::Files)
        );
        assert!(s.right_pane_tabs.contains(&browser_tab));
        s.select_chat(chat_b.clone(), cx);
        assert!(
            !s.right_pane_tabs
                .contains(&sage_gpui::state::RightPaneLens::Files)
        );
        assert!(s.right_pane_tabs.contains(&browser_tab));
        s.open_right_pane_lens(sage_gpui::state::RightPaneLens::Changes, cx);
        s.select_chat(chat_a.clone(), cx);
        assert!(
            s.right_pane_tabs
                .contains(&sage_gpui::state::RightPaneLens::Files)
        );
        assert!(
            !s.right_pane_tabs
                .contains(&sage_gpui::state::RightPaneLens::Changes)
        );
        assert!(s.right_pane_tabs.contains(&browser_tab));
        s.open_right_pane_lens(browser_tab, cx);
        s.create_projectless_new_chat(cx);
        s.open_right_pane_lens(sage_gpui::state::RightPaneLens::Files, cx);
        assert!(s.select_chat_in_project(&proj_id, chat_a.clone(), cx));
        assert_eq!(
            s.right_pane_lens, browser_tab,
            "N-001: returning from project-less Files must restore browser tab, not NewTab"
        );
        assert!(
            !s.right_pane_tabs
                .contains(&sage_gpui::state::RightPaneLens::NewTab),
            "N-001: must not append spurious NewTab on return"
        );
        // S-035: Narrow <= 960 px layout clamps sidebar width at exactly 960 px (fails on < 960).
        s.agent_sidebar_width = 360.0;
        let (sb_at_960, narrow_960) = s.resolve_agent_layout_with_overrides(960.0, None, None);
        let (sb_at_961, _) = s.resolve_agent_layout_with_overrides(961.0, None, None);
        assert!(
            sb_at_960 < sb_at_961,
            "S-035: 960 px viewport must clamp sidebar narrower than 961 px (960={sb_at_960}, 961={sb_at_961})"
        );
        assert!(!narrow_960.show_split);
    });
    let _ = std::fs::remove_dir_all(&base);
}
