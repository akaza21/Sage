//! Black-box contract tests for Wave 8 chat transcript & markdown UX fixes.
//!
//! Contracts locked in:
//! 1. Pi / Node OAuth refresh stack traces classify as `AuthRequired` with a clean human title
//!    (`"Pi's Anthropic login expired"`), concise remediation, `show_open_settings == true`, and
//!    full raw stack trace tucked into `details` (S-08).
//! 2. `CancelledByUser` / `TurnState::Cancelled` turns render their quiet `"Stopped"` row even
//!    when `vm_failed == false` and there is no partial output (S-41).
//! 3. Chat Markdown preprocessing turns single newlines in prose into CommonMark hard breaks while
//!    preserving fenced code blocks and GFM tables untouched, and parses/replaces literal `"[-]"`
//!    plan markers cleanly (S-42, S-35).
//! 4. Find-in-chat occurrence matching counts every non-overlapping case-insensitive match within
//!    a message (not 1 per message) with valid UTF-8 byte ranges (S-45).

use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_acp_store::TurnTerminalReasonProjection;
use sage_gpui::agent::error_format::{
    TurnErrorSeverity, format_turn_error, should_render_turn_terminal_banner,
};
use sage_gpui::agent::selectable_md::{
    PlanStepKind, find_case_insensitive_ranges, parse_plan_checklist_markdown,
    preprocess_chat_markdown,
};

#[test]
fn pi_oauth_node_stack_trace_formats_calmly_as_auth_required() {
    let raw = "OAuth refresh failed for anthropic: Anthropic token [redacted] request failed.\n\
        at postJson ([path])\n\
        at process.processTicksAndRejections (node:internal/process/task_queues:103:5)\n\
        at async refreshAnthropicToken ([path])\n\
        at async FileAuthStorageBackend.withLockAsync ([path])";

    let out = format_turn_error(None, Some(raw), false, 1_700_000_000_000);
    assert_eq!(out.severity, TurnErrorSeverity::AuthRequired);
    assert_eq!(out.title, "Pi's Anthropic login expired");
    let body = out.body.as_deref().unwrap_or("");
    assert!(body.contains("Sign in again"), "unexpected body: {body:?}");
    assert!(!body.contains("processTicksAndRejections"));
    assert!(out.show_open_settings);
    assert_eq!(out.details.as_deref(), Some(raw));
}

#[test]
fn cancelled_by_user_renders_stopped_row_even_when_not_failed() {
    let cancelled = TurnTerminalReasonProjection {
        kind: TurnTerminalReason::CancelledByUser,
        message: None,
        remediation: None,
        resets_at_ms: None,
    };
    assert!(should_render_turn_terminal_banner(
        false,
        false,
        false,
        true,
        TurnState::Completed,
        Some(&cancelled),
    ));
    assert!(should_render_turn_terminal_banner(
        false,
        false,
        false,
        false,
        TurnState::Cancelled,
        None,
    ));
    assert!(!should_render_turn_terminal_banner(
        false,
        false,
        false,
        true,
        TurnState::Completed,
        None,
    ));

    let formatted = format_turn_error(Some(&cancelled), None, false, 0);
    assert_eq!(formatted.severity, TurnErrorSeverity::Interrupted);
    assert_eq!(formatted.title, "Stopped");
}

#[test]
fn markdown_preprocessing_preserves_prose_newlines_fences_tables_and_plan_markers() {
    assert_eq!(preprocess_chat_markdown("1\n2\n3"), "1  \n2  \n3");

    let fenced = "Intro\nLine 2\n\n```text\n+---+\n| a |\n+---+\n```\n\n| Flag | Value |\n| --- | --- |\n| `--a` | 1 |";
    let processed = preprocess_chat_markdown(fenced);
    assert!(processed.starts_with("Intro  \nLine 2\n\n"));
    assert!(processed.contains("```text\n+---+\n| a |\n+---+\n```"));
    assert!(processed.contains("| Flag | Value |\n| --- | --- |\n| `--a` | 1 |"));

    let plan_md = "### Plan\n\n- [-] Load workspace map\n- [ ] Verify citations\n- [x] Done step\n";
    let parsed = parse_plan_checklist_markdown(plan_md).expect("plan checklist should parse");
    assert_eq!(parsed.steps.len(), 3);
    assert_eq!(parsed.steps[0].0, PlanStepKind::InProgress);
    assert_eq!(parsed.steps[1].0, PlanStepKind::Pending);
    assert_eq!(parsed.steps[2].0, PlanStepKind::Completed);
    assert!(!preprocess_chat_markdown(plan_md).contains("[-]"));
}

#[test]
fn find_in_chat_counts_every_occurrence_case_insensitively() {
    let msg = "First [redacted] and [REDACTED], then redacted again (≤4 redacted)";
    let ranges = find_case_insensitive_ranges(msg, "redacted");
    assert_eq!(ranges.len(), 4);
    for r in &ranges {
        assert!(msg[r.clone()].eq_ignore_ascii_case("redacted"));
    }
    assert!(find_case_insensitive_ranges(msg, "").is_empty());
    assert!(find_case_insensitive_ranges(msg, "nonexistent").is_empty());
}
