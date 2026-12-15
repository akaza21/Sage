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
        transcript_display_prefs::collapsed_turn_summary_label,
        transcript_format::{format_work_duration, resolved_turn_work_bounds, working_turn_label},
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

    // 4. V3: terminal turn with terminal_at=None falls back to max item terminal_at (never
    //    updated_at) and uses consistent half-up rounding across collapsed/expanded labels.
    use sage_acp_protocol::contract::{
        BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId,
        SageItemId, SageProjectId, SageTurnId,
    };
    use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
    use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection};

    assert_eq!(format_work_duration(1_000, 43_795).as_deref(), Some("43s"));
    assert_eq!(format_work_duration(1_000, 13_400).as_deref(), Some("12s"));
    assert_eq!(format_work_duration(10_000, 10_500), None);
    let pid = SageProjectId::parse("proj-v3".to_owned()).unwrap();
    let cid = SageChatId::parse("chat-v3".to_owned()).unwrap();
    let sid = SageAgentSessionId::parse("sess-v3".to_owned()).unwrap();
    let tid = SageTurnId::parse("turn-v3".to_owned()).unwrap();
    let mk_turn = |updated_at: i64| TurnProjection {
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
            vec![ItemProjection {
                id: SageItemId::parse("item-v3".to_owned()).unwrap(),
                project_id: pid.clone(),
                chat_id: cid.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1_000,
                updated_at: 43_200,
                terminal_at: Some(43_200),
                content: ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("text", "ok").unwrap(),
                    phase: None,
                },
            }],
        )
        .unwrap(),
        activities: BoundedVec::new("activities", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("browser_operations", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    let (s1, e1) = resolved_turn_work_bounds(&mk_turn(44_900), 999_999);
    let (s2, e2) = resolved_turn_work_bounds(&mk_turn(99_900), 999_999);
    assert_eq!(
        collapsed_turn_summary_label(s1, e1, 2),
        "Worked for 42s · 2 actions"
    );
    assert_eq!(
        collapsed_turn_summary_label(s1, e1, 2),
        collapsed_turn_summary_label(s2, e2, 2),
        "V3: later updated_at bump must not drift a terminal turn's Worked for label"
    );
    assert_eq!(
        working_turn_label(1_000, Some(43_200), 44_900),
        "Working for 42s"
    );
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
