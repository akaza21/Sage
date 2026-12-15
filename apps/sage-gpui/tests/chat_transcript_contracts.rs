//! Black-box contract tests for chat transcript, composer, and markdown UX invariants.
//!
//! Contracts locked in:
//! 1. Pi / Node OAuth refresh stack traces classify as `AuthRequired` with a clean human title
//!    (`"Pi's Anthropic login expired"`), concise remediation, `show_open_settings == true`, and
//!    full raw stack trace tucked into `details` (S-08).
//! 2. `CancelledByUser` / `TurnState::Cancelled` turns render their quiet `"Stopped"` row even
//!    when `vm_failed == false` and there is no partial output (S-41).
//! 3. Chat Markdown preprocessing turns single newlines in prose into CommonMark hard breaks while
//!    preserving fenced code blocks and GFM tables untouched, and formats Plan checklists into
//!    selectable Markdown with clean Unicode glyphs (`◉`, `○`, `✓`, `✕`) (S-42, S-35, S-63).
//! 4. Find-in-chat counts every non-overlapping case-insensitive match against rendered plain text
//!    (ignoring link URLs and Markdown syntax) so `"k of N"` matches highlights 1-to-1 (S-45, S-62).
//! 5. Plan `Proceed` hides on failed/stopped/cancelled/torn-down turns and sends remaining plan
//!    step titles concisely when clicked (S-51).
//! 6. Attachment filename store persists across restarts (bounded to 512 entries) and the per-pane
//!    cache serves repeat renders without re-decoding or re-hashing (S-48, S-60).
//! 7. Harness switch preserves supported access modes and emits a notice on fallback (S-06, S-64).
//! 8. Fenced code blocks reserve top clearance and an opaque theme-aware pill behind the Copy
//!    corner (S-66).
//! 9. Fallback artifact collection skips ordinary heading/code replies and stopped/failed turns,
//!    keeping only explicit Plans, Mermaid/SVG diagrams, and ExtensionMessages (S-67).
//! 10. User bubble fenced code blocks strip ` ``` ` delimiters, handle clamped unclosed fences,
//!     and preserve Find occurrence counts across segments (S-70); split composer footer drops
//!     `"Work in"` and tightens pill spacing.

use gpui::{AbsoluteLength, AppContext as _, DefiniteLength, Overflow, TestAppContext, px};
use gpui_component::ActiveTheme as _;
use gpui_component::text::TextViewState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode as M};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState, TurnTerminalReason};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, PlanEntry, PlanEntryState, TextRole, TurnProjection,
    TurnTerminalReasonProjection,
};
use sage_gpui::agent::error_format::{
    AuthExpired, TurnErrorSeverity, format_turn_error, format_turn_error_for_harness,
    should_render_turn_terminal_banner,
};
use sage_gpui::agent::resolve_footer_layout;
use sage_gpui::agent::selectable_md::{
    PlanStepKind, count_text_view_find_matches, escape_markdown_inline,
    find_case_insensitive_ranges, parse_plan_checklist_markdown, preprocess_chat_markdown,
};
use sage_gpui::agent::transcript_format::{
    AttachmentNameCache, AttachmentNameStore, MAX_REMEMBERED_IMAGE_NAMES, PlanProceedGate,
    build_plan_proceed_prompt, clamp_prompt_preview, resolve_harness_switch_access_mode,
    should_show_plan_proceed,
};
use sage_gpui::agent::{
    CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX, CODE_BLOCK_HORIZONTAL_PADDING_PX,
    UserBubbleSegment, chat_text_view_style, code_block_corner_colors,
    count_user_bubble_find_matches, parse_user_bubble_segments,
};
use sage_gpui::editor::collect_chat_artifact_summaries;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::LoadedChat;
use sage_gpui::theme::apply_sage_theme;
use sage_ui_model::ChatViewModelCache;
use sage_workbench_store::UiTheme;
use uuid::Uuid;

#[test]
fn pi_oauth_node_stack_trace_formats_calmly_as_auth_required() {
    let raw = "OAuth refresh failed for anthropic: Anthropic token [redacted] request failed.\n\
        at postJson ([path])\n\
        at process.processTicksAndRejections (node:internal/process/task_queues:103:5)\n\
        at async refreshAnthropicToken ([path])\n\
        at async FileAuthStorageBackend.withLockAsync ([path])";

    let out = format_turn_error_for_harness(None, Some(raw), false, 1_700_000_000_000, Some("Pi"));
    assert_eq!(out.severity, TurnErrorSeverity::AuthRequired);
    assert_eq!(out.title, "Pi's Anthropic login expired");
    assert_eq!(
        out.auth_expired,
        Some(AuthExpired {
            harness_display_name: Some(SafeText::new("h", "Pi").unwrap()),
            provider: Some(SafeText::new("p", "Anthropic").unwrap()),
        })
    );
    let generic = format_turn_error(None, Some(raw), false, 1_700_000_000_000);
    assert_eq!(generic.title, "Anthropic login expired");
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

#[test]
fn plan_proceed_hides_on_unclean_turns_and_includes_remaining_steps() {
    let base = PlanProceedGate {
        is_latest_turn: true,
        chat_running: false,
        vm_failed: false,
        vm_stopped: false,
        has_failure_item: false,
        turn_state: TurnState::Completed,
        has_terminal_reason: false,
        done: 1,
        total: 3,
    };
    assert!(should_show_plan_proceed(base));

    let blocked_cases = [
        PlanProceedGate {
            is_latest_turn: false,
            ..base
        },
        PlanProceedGate {
            chat_running: true,
            ..base
        },
        PlanProceedGate {
            vm_failed: true,
            ..base
        },
        PlanProceedGate {
            vm_stopped: true,
            ..base
        },
        PlanProceedGate {
            has_failure_item: true,
            ..base
        },
        PlanProceedGate {
            turn_state: TurnState::Cancelled,
            ..base
        },
        PlanProceedGate {
            turn_state: TurnState::Failed,
            ..base
        },
        PlanProceedGate {
            has_terminal_reason: true,
            ..base
        },
        PlanProceedGate { done: 3, ..base },
    ];
    for gate in blocked_cases {
        assert!(!should_show_plan_proceed(gate), "expected hidden: {gate:?}");
    }

    let step = |label: &str, state: PlanEntryState| PlanEntry {
        label: SafeText::new("planStep", label).expect("valid plan label"),
        state,
    };
    let entries = vec![
        step("Inspect logs", PlanEntryState::Completed),
        step("Patch parser", PlanEntryState::InProgress),
        step("Run contract tests", PlanEntryState::Pending),
    ];
    let prompt = build_plan_proceed_prompt(&entries);
    assert!(prompt.starts_with("Proceed with this plan:\n"));
    assert!(prompt.contains("- Patch parser"));
    assert!(prompt.contains("- Run contract tests"));
    assert!(!prompt.contains("Inspect logs"));
}

#[test]
fn attachment_name_store_persists_with_bound_and_cache_avoids_rehash() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "sage-att-names-test-{}-{}",
        std::process::id(),
        sage_core::time::now_millis()
    ));
    let store_path = tmp_dir.join("attachment-names.json");

    let mut store = AttachmentNameStore::default();
    assert!(store.remember(b"png-bytes-alpha", "architecture-diagram.png"));
    assert!(store.remember(b"jpg-bytes-beta", "screenshot-2026.jpg"));
    store.save(&store_path);

    let reloaded = AttachmentNameStore::load(&store_path);
    assert_eq!(
        reloaded.lookup(b"png-bytes-alpha").as_deref(),
        Some("architecture-diagram.png")
    );
    assert_eq!(
        reloaded.lookup(b"jpg-bytes-beta").as_deref(),
        Some("screenshot-2026.jpg")
    );

    // Bounded capacity (512 entries): oldest evicted when cap exceeded.
    let mut bounded = AttachmentNameStore::default();
    for i in 0..(MAX_REMEMBERED_IMAGE_NAMES + 8) {
        let payload = format!("img-payload-{i}");
        bounded.remember(payload.as_bytes(), &format!("shot-{i}.png"));
    }
    assert_eq!(bounded.len(), MAX_REMEMBERED_IMAGE_NAMES);
    assert_eq!(bounded.lookup(b"img-payload-0"), None);
    assert_eq!(
        bounded
            .lookup(format!("img-payload-{}", MAX_REMEMBERED_IMAGE_NAMES + 7).as_bytes())
            .as_deref(),
        Some(format!("shot-{}.png", MAX_REMEMBERED_IMAGE_NAMES + 7).as_str())
    );

    // Per-pane cache invokes resolver once and serves repeat frames without re-hashing.
    let mut cache = AttachmentNameCache::default();
    let mut calls = 0usize;
    let first = cache.resolve_or_insert("item-1", 0, 128, || {
        calls += 1;
        Some("architecture-diagram.png".to_owned())
    });
    let second = cache.resolve_or_insert("item-1", 0, 128, || {
        calls += 1;
        Some("should-not-run.png".to_owned())
    });
    assert_eq!(first.as_deref(), Some("architecture-diagram.png"));
    assert_eq!(second, first);
    assert_eq!(calls, 1);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[gpui::test]
fn find_in_chat_counts_rendered_text_view_not_markdown_syntax_or_urls(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let md = "See [the guide](https://example.com/secret-needle) with **bold** and `inline_code`.\n\
Also check **guide** in plain prose.\n\
```rust\n\
let guide = \"secret-needle\";\n\
```";
    let processed = preprocess_chat_markdown(md);
    let tv = cx.new(|cx| TextViewState::markdown(&processed, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let rendered = tv.read(cx).rendered_text();
        let text = rendered.as_str();
        assert!(!text.contains("https://example.com/secret-needle"));
        assert!(!text.contains("**"));
        assert!(!text.contains('`'));
        assert!(text.contains("inline_code"));
        assert_eq!(count_text_view_find_matches(&tv, "secret-needle", cx), 1);
        assert_eq!(count_text_view_find_matches(&tv, "guide", cx), 3);
        assert_eq!(count_text_view_find_matches(&tv, "**", cx), 0);
    });
}

#[gpui::test]
fn plan_checklist_renders_selectable_unicode_glyphs_and_escapes_labels(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let plan_md = "### Plan\n\n\
- [x] Read codebase\n\
- [-] Implement *fix* for `foo_bar` [link](https://example.com)\n\
- [ ] Verify live\n\
- [!] Blocked check\n";
    let processed = preprocess_chat_markdown(plan_md);
    assert!(processed.contains("✓ Read codebase"));
    assert!(processed.contains("○ Verify live"));
    assert!(processed.contains("✕ Blocked check"));
    assert!(!processed.contains("[-]"));
    assert!(!processed.contains("[ ]"));
    assert!(!processed.contains("[x]"));
    assert_eq!(escape_markdown_inline("a_b *c* `d`"), r"a\_b \*c\* \`d\`");

    let tv = cx.new(|cx| TextViewState::markdown(&processed, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let rendered = tv.read(cx).rendered_text();
        let text = rendered.as_str();
        assert!(
            text.contains("Implement *fix* for `foo_bar` [link](https://example.com)"),
            "expected escaped plan step label to render literally, got: {text:?}"
        );
        assert_eq!(count_text_view_find_matches(&tv, "foo_bar", cx), 1);
    });
}

#[test]
fn harness_switch_preserves_supported_access_mode_and_notifies_on_fallback() {
    let cap = |id: M, label: &str, fallback: bool| AccessModeCapability {
        id,
        label: label.to_owned(),
        description: String::new(),
        session_mode_id: None,
        fallback,
    };
    let claude_modes = vec![
        cap(M::ReadOnly, "Read-only", true),
        cap(M::Auto, "Auto", false),
        cap(M::FullAccess, "Full access", false),
    ];
    let pi_modes = vec![
        cap(M::ReadOnly, "Read-only", true),
        cap(M::Ask, "Ask each time", false),
    ];
    let codex_modes = vec![
        cap(M::ReadOnly, "Read-only", true),
        cap(M::WorkspaceWrite, "Workspace edits", false),
    ];

    let keep = resolve_harness_switch_access_mode(M::Auto, &claude_modes, "Claude Code");
    assert_eq!(keep.resolved_mode, M::Auto);
    assert!(!keep.changed);
    assert_eq!(keep.notice, None);

    let unprobed = resolve_harness_switch_access_mode(M::Auto, &[], "Claude Code");
    assert_eq!(unprobed.resolved_mode, M::Auto);
    assert!(!unprobed.changed);
    assert_eq!(unprobed.notice, None);

    let fallback_pi = resolve_harness_switch_access_mode(M::Auto, &pi_modes, "Pi");
    assert_eq!(fallback_pi.resolved_mode, M::Ask);
    assert!(fallback_pi.changed);
    assert!(
        fallback_pi
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Ask each time") && n.contains("Pi"))
    );

    let fallback_codex = resolve_harness_switch_access_mode(M::Auto, &codex_modes, "Codex");
    assert_eq!(fallback_codex.resolved_mode, M::WorkspaceWrite);
    assert!(fallback_codex.changed);
    assert!(
        fallback_codex
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Workspace edits") && n.contains("Codex"))
    );
}

#[gpui::test]
fn code_block_copy_pill_reserves_slim_header_without_excess_right_padding(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let style = chat_text_view_style();
    assert_eq!(style.code_block.overflow.x, Some(Overflow::Scroll));
    let px_val = |d: Option<DefiniteLength>| match d {
        Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(v))) => f32::from(v),
        other => panic!("expected px padding, got {other:?}"),
    };
    assert_eq!(
        px_val(style.code_block.padding.top),
        CODE_BLOCK_HEADER_CLEARANCE_PX
    );
    assert_eq!(
        px_val(style.code_block.padding.bottom),
        CODE_BLOCK_BOTTOM_PADDING_PX
    );
    assert_eq!(
        px_val(style.code_block.padding.right),
        CODE_BLOCK_HORIZONTAL_PADDING_PX
    );
    assert!(
        (24.0..=30.0).contains(&px_val(style.code_block.padding.top))
            && px_val(style.code_block.padding.right) <= 16.0
    );
    for ui_theme in [UiTheme::Dark, UiTheme::Light] {
        cx.update(|cx| {
            apply_sage_theme(ui_theme, None, cx);
            let c = code_block_corner_colors(cx.theme());
            assert!(c.bg.a == 1.0 && c.hover_bg != c.bg && c.border != c.bg);
        });
    }
}

#[test]
fn artifacts_ignore_ordinary_replies_and_aborted_turns_while_keeping_explicit_artifacts() {
    let base = std::env::temp_dir().join(format!("sage-s67-art-{}", Uuid::new_v4()));
    let profile = base.join("profile");
    let repo = base.join("repo");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let runtime = BackendRuntime::open_in(profile).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project");
    let chat_id = runtime.create_chat(&project.id).expect("create chat");
    let template = runtime
        .load_chat_page(&project.id, &chat_id)
        .expect("load empty page");

    let pid = template.project_id.clone();
    let cid = template.chat_id.clone();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let make_item = |ordinal: u64, content: ItemContent| ItemProjection {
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
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        tool_state: None,
        content,
    };
    let make_turn =
        |state: TurnState, reason: Option<TurnTerminalReason>, items: Vec<ItemProjection>| {
            TurnProjection {
                conversation_target: true,
                attached_context: Vec::new(),
                session_action: None,
                command: None,
                id: tid.clone(),
                session_id: sid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                state,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1,
                updated_at: 1,
                terminal_at: Some(1),
                usage: None,
                terminal_reason: reason.map(|kind| TurnTerminalReasonProjection {
                    kind,
                    message: None,
                    remediation: None,
                    resets_at_ms: None,
                }),
                items: BoundedVec::new("items", items).unwrap(),
                activities: BoundedVec::new("activities", Vec::new()).unwrap(),
                browser_operations: BoundedVec::new("browser_operations", Vec::new()).unwrap(),
                browser_operations_collapsed: 0,
                session_activities: Vec::new(),
            }
        };
    let loaded_from = |turns: Vec<TurnProjection>| {
        let mut page = template.clone();
        page.turns = BoundedVec::new("turns", turns).unwrap();
        let mut cache = ChatViewModelCache::new();
        let view = cache.apply_page(&page).clone();
        LoadedChat { page, cache, view }
    };

    // Ordinary completed replies with headings + non-mermaid code fences -> ZERO artifacts.
    let ordinary = loaded_from(vec![make_turn(
        TurnState::Completed,
        None,
        vec![make_item(
            1,
            ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new(
                    "text",
                    "# Summary\n\nHere is a snippet:\n\n```rust\nfn main() {}\n```\n",
                )
                .unwrap(),
                phase: None,
            },
        )],
    )]);
    assert!(collect_chat_artifact_summaries(&ordinary).is_empty());

    // Stopped / cancelled / failed / interrupted turns drop partial prose & unclosed fences,
    // while preserving already-completed Plan and closed Mermaid diagrams (S-77).
    let mermaid_text = || ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", "```mermaid\nflowchart TD\n  A --> B\n```").unwrap(),
        phase: None,
    };
    let partial_aborted_text = || ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", "# Half essay\n\n```mermaid\nflowchart TD\n  A -->").unwrap(),
        phase: None,
    };
    let plan_item = || ItemContent::Plan {
        entries: BoundedVec::new(
            "entries",
            vec![PlanEntry {
                label: SafeText::new("label", "Ship fix").unwrap(),
                state: PlanEntryState::Completed,
            }],
        )
        .unwrap(),
        markdown: None,
    };
    for (state, reason) in [
        (TurnState::Cancelled, None),
        (TurnState::Failed, None),
        (TurnState::Cancelling, None),
        (TurnState::Interrupted, None),
        (
            TurnState::Completed,
            Some(TurnTerminalReason::CancelledByUser),
        ),
    ] {
        let partial_only = loaded_from(vec![make_turn(
            state,
            reason,
            vec![make_item(1, partial_aborted_text())],
        )]);
        assert!(
            collect_chat_artifact_summaries(&partial_only).is_empty(),
            "aborted turn partial prose/unclosed fence ({state:?}, {reason:?}) must produce no artifacts"
        );
        let with_completed_artifacts = loaded_from(vec![make_turn(
            state,
            reason,
            vec![make_item(1, plan_item()), make_item(2, mermaid_text())],
        )]);
        let kinds: Vec<&'static str> = collect_chat_artifact_summaries(&with_completed_artifacts)
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        assert_eq!(
            kinds,
            vec!["Diagram", "Plan"],
            "completed diagram and plan must survive stop/fail ({state:?}, {reason:?})"
        );
    }

    // Completed explicit Plan, Mermaid, SVG, and ExtensionMessage ARE collected (never "Doc").
    let plan = plan_item();
    let svg = ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new(
            "text",
            "## Diagram\n\n<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>",
        )
        .unwrap(),
        phase: None,
    };
    let ext = ItemContent::ExtensionMessage {
        label: SafeText::new("label", "Audit Note").unwrap(),
        text: SafeText::new("text", "Detailed extension note").unwrap(),
        details: None,
    };
    let explicit = loaded_from(vec![make_turn(
        TurnState::Completed,
        None,
        vec![
            make_item(1, plan),
            make_item(2, mermaid_text()),
            make_item(3, svg),
            make_item(4, ext),
        ],
    )]);
    let kinds: Vec<&'static str> = collect_chat_artifact_summaries(&explicit)
        .into_iter()
        .map(|(_, k)| k)
        .collect();
    assert_eq!(kinds, vec!["Note", "Diagram", "Diagram", "Plan"]);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn user_bubble_segments_strip_fences_handle_unclosed_clamps_and_align_find_offsets() {
    // Plain prose and inline triple-backtick spans stay Prose.
    assert_eq!(
        parse_user_bubble_segments("Hello\nRun ```cargo test``` now"),
        vec![UserBubbleSegment::Prose(
            "Hello\nRun ```cargo test``` now".to_owned()
        )]
    );

    // Fenced ASCII box diagram strips ``` delimiters and keeps exact box-drawing alignment.
    let prompt = "Check box:\n\n```text\n+-----+\n| OK! |\n+-----+\n```\n\nStill ok?";
    let segs = parse_user_bubble_segments(prompt);
    assert_eq!(
        segs,
        vec![
            UserBubbleSegment::Prose("Check box:".to_owned()),
            UserBubbleSegment::CodeBlock {
                lang: Some("text".to_owned()),
                code: "+-----+\n| OK! |\n+-----+".to_owned(),
            },
            UserBubbleSegment::Prose("Still ok?".to_owned()),
        ]
    );
    // Find match count across rendered segments matches raw text 1-to-1.
    let seg_matches: usize = segs
        .iter()
        .map(|seg| match seg {
            UserBubbleSegment::Prose(s) => find_case_insensitive_ranges(s, "ok").len(),
            UserBubbleSegment::CodeBlock { lang, code } => {
                lang.as_deref()
                    .map_or(0, |l| find_case_insensitive_ranges(l, "ok").len())
                    + find_case_insensitive_ranges(code, "ok").len()
            }
        })
        .sum();
    assert_eq!(
        seg_matches,
        find_case_insensitive_ranges(prompt, "ok").len()
    );
    assert_eq!(count_user_bubble_find_matches(prompt, "ok"), 2);
    assert_eq!(
        count_user_bubble_find_matches(prompt, "```"),
        0,
        "stripped fence delimiters must not count as Find matches (S-80)"
    );

    // 6-line clamped prompt cutting mid-fence closes the trailing CodeBlock gracefully.
    let long = "Intro\n```rust\nline1();\nline2();\nline3();\nline4();\nline5();\n```";
    let (clamped, is_clamped) = clamp_prompt_preview(long);
    assert!(is_clamped);
    assert_eq!(
        parse_user_bubble_segments(&clamped),
        vec![
            UserBubbleSegment::Prose("Intro".to_owned()),
            UserBubbleSegment::CodeBlock {
                lang: Some("rust".to_owned()),
                code: "line1();\nline2();\nline3();\nline4();".to_owned(),
            },
        ]
    );

    // Split composer footer drops redundant "Work in" prefix and tightens pill geometry.
    let wide = resolve_footer_layout(false, false);
    let split = resolve_footer_layout(false, true);
    let narrow = resolve_footer_layout(true, false);
    assert!(wide.show_work_in_prefix);
    assert!(!split.show_work_in_prefix);
    assert!(!narrow.show_work_in_prefix);
    assert!(split.pill_px < wide.pill_px);
    assert!(split.row_gap < wide.row_gap);
    assert!(split.access_max_w >= 140.0);
}

#[gpui::test]
fn find_recounts_every_match_when_large_markdown_async_parse_lands(cx: &mut TestAppContext) {
    use gpui::{IntoElement, ParentElement as _, Styled as _, div};
    use sage_gpui::agent::RenderedFindRegistry;
    use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectableMarkdown, SelectionScope};
    use std::cell::Cell;
    use std::rc::Rc;

    cx.update(gpui_component::init);
    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let dirty_hits = Rc::new(Cell::new(0usize));
    let dirty_cb = dirty_hits.clone();
    cx.update(|cx| {
        RenderedFindRegistry::set_invalidator(
            scope,
            Rc::new(move |_| dirty_cb.set(dirty_cb.get() + 1)),
            cx,
        );
    });

    // >6 KiB markdown triggers gpui-base's async background parser; "schema" appears 8 times
    // across headings, prose, a table, and a fenced code block.
    let filler = "Architecture review details without the target word.\n".repeat(120);
    let big_md = format!(
        "# Schema Overview\n\n\
         The SQLite schema owns durable state.\n\n\
         {filler}\n\
         | Layer | Schema Role |\n\
         | --- | --- |\n\
         | Store | Validates schema migrations |\n\n\
         ```sql\n-- schema check\nCREATE TABLE schema_meta(v INTEGER);\n```\n\n\
         Final schema note and trailing schema summary.\n"
    );
    assert!(big_md.len() > 5000);

    struct Host {
        md: String,
        scope: SelectionScope,
    }
    impl gpui::Render for Host {
        fn render(
            &mut self,
            _w: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().size_full().child(
                SelectableMarkdown::new("big-schema-md", self.md.clone(), self.scope)
                    .find_item("item-big", 0),
            )
        }
    }
    let (_view, vcx) = cx.add_window_view(|_, _| Host { md: big_md, scope });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    let total: usize = vcx.update(|_, cx| {
        RenderedFindRegistry::views_for_item(scope, "item-big", cx)
            .into_iter()
            .map(|(_, tv)| count_text_view_find_matches(&tv, "schema", cx))
            .sum()
    });
    assert_eq!(
        total, 8,
        "Find must count every rendered occurrence of 'schema'"
    );
    assert!(
        dirty_hits.get() >= 1,
        "async >4 KiB parse completion must notify RenderedFindRegistry even when find_query was None"
    );
}

#[gpui::test]
fn find_jump_reveals_deep_markdown_match_on_repeated_enter_and_resize_anchor_holds(
    cx: &mut TestAppContext,
) {
    use gpui::{
        InteractiveElement as _, IntoElement, ParentElement as _, ScrollHandle, SharedString,
        StatefulInteractiveElement as _, Styled as _, div, point,
    };
    use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectableMarkdown, SelectionScope};

    cx.update(gpui_component::init);
    let filler = (0..80)
        .map(|i| format!("Paragraph {i}: architecture notes about persistence and routing.\n\n"))
        .collect::<String>();
    let long_md = format!("{filler}## 5. Workspace, editor\n\nSection five body text.\n\n{filler}");

    struct ScrollHost {
        md: String,
        scroll: ScrollHandle,
        query: Option<SharedString>,
        occ: Option<usize>,
        jump_nonce: u64,
    }
    impl gpui::Render for ScrollHost {
        fn render(
            &mut self,
            _w: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .id("find-reveal-scroll")
                .w(px(360.0))
                .h(px(280.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    SelectableMarkdown::new(
                        "deep-find-md",
                        self.md.clone(),
                        SelectionScope::ChatPane(ChatScopeSlot::Primary),
                    )
                    .find_item("item-deep", 0)
                    .find_highlight(self.query.clone(), self.occ)
                    .find_jump_nonce(self.jump_nonce)
                    .reveal_in(self.scroll.clone()),
                )
        }
    }

    let scroll = ScrollHandle::new();
    let scroll_check = scroll.clone();
    let (host, vcx) = cx.add_window_view(|_, _| ScrollHost {
        md: long_md,
        scroll,
        query: Some(SharedString::from("workspace, editor")),
        occ: Some(0),
        jump_nonce: 0,
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    // Debounce highlight (jump_nonce == 0) does not yank scroll before Enter.
    assert!(
        f32::from(scroll_check.offset().y).abs() < 1.0,
        "typing query without jumping should keep scroll at top, got {:?}",
        scroll_check.offset()
    );

    // First Enter on single "1 of 1" match (jump_nonce -> 1) scrolls straight to section 5.
    host.update(vcx, |h, cx| {
        h.jump_nonce = 1;
        cx.notify();
    });
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    let after_first = f32::from(scroll_check.offset().y);
    assert!(
        after_first < -400.0,
        "Enter on deep match must reveal section 5 below top, got y={after_first}"
    );

    // Scroll back to top and press Enter AGAIN on the same "1 of 1" match (jump_nonce -> 2).
    scroll_check.set_offset(point(px(0.0), px(0.0)));
    host.update(vcx, |h, cx| {
        h.jump_nonce = 2;
        cx.notify();
    });
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    let after_second = f32::from(scroll_check.offset().y);
    assert!(
        after_second < -400.0,
        "Repeated Enter on same '1 of 1' match must re-reveal it, got y={after_second}"
    );

    // U2 + U6 (L6 + S-111): Drive a real WorkbenchView with a long multi-section Markdown reply
    // to prove: (a) resizing wide -> narrow preserves the exact visible heading at viewport top,
    // (b) reopening Find selects the prior query so typing replaces it instead of appending, and
    // (c) temporary split collapse via opening/closing the right pane preserves Find & split state.
    let base = std::env::temp_dir().join(format!("sage-u2-u6-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let cid_a = rt.create_chat(&proj.id).unwrap();
    let cid_b = rt.create_chat(&proj.id).unwrap();
    let mut page_a = rt.load_chat_page(&proj.id, &cid_a).unwrap();
    let page_b = rt.load_chat_page(&proj.id, &cid_b).unwrap();

    let mut long_sections = String::new();
    for s in 1..=8 {
        if s == 5 {
            long_sections.push_str("## 5. Workspace, editor\n\n");
            long_sections.push_str(
                "1. Unique deep needle xylophone inside section five with detailed explanation that wraps across many lines when narrow.\n\n   Continuation paragraph indented inside list item one.\n\n2. Second numbered item proving lists stay unbroken.\n\n",
            );
        } else {
            long_sections.push_str(&format!("## {s}. Architecture section {s}\n\n"));
        }
        for p in 0..5 {
            long_sections.push_str(&format!(
                "Section {s} paragraph {p} discusses Git and terminal orchestration, persistence boundaries, and reflow layout across desktop and narrow widths.\n\n"
            ));
        }
    }
    let item_id = SageItemId::parse(Uuid::new_v4().to_string()).unwrap();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let make_long_turn = |chat_id: &sage_acp_protocol::contract::SageChatId| TurnProjection {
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
        updated_at: 43_500,
        terminal_at: Some(43_500),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new(
            "items",
            vec![ItemProjection {
                id: item_id.clone(),
                project_id: page_a.project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1_000,
                updated_at: 43_500,
                terminal_at: Some(43_500),
                tool_state: None,
                content: ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("text", long_sections.clone()).unwrap(),
                    phase: None,
                },
            }],
        )
        .unwrap(),
        activities: BoundedVec::new("acts", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("ops", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    page_a.turns = BoundedVec::new("turns", vec![make_long_turn(&page_a.chat_id)]).unwrap();
    let mut cache_a = ChatViewModelCache::new();
    let view_a = cache_a.apply_page(&page_a).clone();
    let mut cache_b = ChatViewModelCache::new();
    let view_b = cache_b.apply_page(&page_b).clone();

    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.active_chat_id = Some(cid_a.clone());
        s.sidebar_collapsed = true;
        s.chat_pages.insert(
            cid_a.clone(),
            LoadedChat {
                page: page_a,
                cache: cache_a,
                view: view_a,
            },
        );
        s.chat_pages.insert(
            cid_b.clone(),
            LoadedChat {
                page: page_b,
                cache: cache_b,
                view: view_b,
            },
        );
        s
    });

    struct ResizableWorkbench {
        width: f32,
        inner: gpui::Entity<sage_gpui::shell::WorkbenchView>,
    }
    impl gpui::Render for ResizableWorkbench {
        fn render(
            &mut self,
            _w: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .w(px(self.width))
                .h(px(640.0))
                .child(self.inner.clone())
        }
    }

    let state_for_win = state.clone();
    let (wb_host, wb_vcx) = cx.add_window_view(move |window, cx| {
        let inner = cx.new(|cx| sage_gpui::shell::WorkbenchView::new(state_for_win, window, cx));
        ResizableWorkbench {
            width: 1200.0,
            inner,
        }
    });
    let draw_settle = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..4 {
            vcx.update(|w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    };
    draw_settle(wb_vcx);

    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    // V4: Scroll up WITHOUT Find (pure mouse wheel from bottom) so section 5 sits near viewport
    // top, settle the line-level anchor, resize 1200px -> 520px, and verify:
    // (a) unsplit TextView height is pixel-identical, (b) section 5 stays within <= 24px (1 line),
    // and (c) follow_bottom never re-engages after a subsequent projection notify.
    let initial_tv_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        assert_eq!(
            views.len(),
            1,
            "V4: ordinary long Markdown must render as one unsplit TextView (no re-chunking)"
        );
        views[0].1.read(cx).bounds()
    });
    // Wheel up from bottom to land section 5 right at viewport top (36px titlebar + 44px header = 80px).
    let cur_scroll_y = (80.0 - f32::from(initial_tv_bounds.top())).max(0.0);
    let scroll_up_px =
        (cur_scroll_y - f32::from(initial_tv_bounds.size.height) * 0.50 + 42.0).max(120.0);
    wb_vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(600.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(scroll_up_px))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(wb_vcx);
    let real_wide_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    // X1: small width change (1200 -> 1100) keeps section 5 visible so `on_reveal` won't fire;
    // the next-frame fallback must still hold the line within <= 24px AND clear `restore_pending`
    // so scrolling back to the bottom resumes follow-bottom.
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 1100.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let real_small_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    wb_vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(550.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-25_000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(wb_vcx);
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 520.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let bottom_after_small_resume = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        f32::from(views[0].1.read(cx).bounds().bottom())
    });
    assert!(
        bottom_after_small_resume <= 760.0,
        "X1: scrolling to bottom after small resize must resume follow-bottom (tv bottom={bottom_after_small_resume})"
    );
    // Restore 1200px and wheel back up to section 5 for the large-reflow (1200 -> 520) anchor check.
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 1200.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(600.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(scroll_up_px))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(wb_vcx);
    let real_wide_bounds_2 = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 520.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let real_narrow_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        assert_eq!(views.len(), 1);
        views[0].1.read(cx).bounds()
    });
    state.update(wb_vcx, |s, cx| {
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    draw_settle(wb_vcx);
    let narrow_top_after_notify = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        f32::from(views[0].1.read(cx).bounds().top())
    });

    // U6-L6 + Live P3 + Live P2: Restore wide width at bottom, open Find -> type "section" ->
    // close -> reopen -> type "xylophone" + IMMEDIATE first Enter (without waiting for debounce!)
    // -> verify first Enter queues and reveals section 5, then resize 1200 -> 520 AND close Find
    // -> verify anchor holds and never jumps back to the end of the chat.
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 1200.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(600.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-25_000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_keystrokes("s e c t i o n");
    draw_settle(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_keystrokes("x y l o p h o n e");
    // Live P3: press Enter immediately while debounce / async recount has not finished yet.
    wb_vcx.simulate_keystrokes("enter");
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    let find_wide_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    // Live P2: resize immediately after a Find jump (while Find is open, then after closing Find)
    // must keep section 5 anchored and never jump to the end of the chat.
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 520.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let find_resized_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let after_close_520_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 1200.0;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let post_close_find_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });

    // U6-S111: Split chats with Find open -> temporarily collapse split by opening right pane ->
    // close right pane -> verify split restored and Find state still intact.
    wb_host.update(wb_vcx, |h, cx| {
        h.width = 1150.0;
        cx.notify();
    });
    state.update(wb_vcx, |s, cx| {
        s.split_chats = Some(sage_domain::chat::AgentChatSplit {
            project_id: proj.id.clone(),
            primary_chat_id: cid_a.clone(),
            secondary_chat_id: cid_b.clone(),
            split_percent: 50,
        });
        s.active_chat_id = Some(cid_a.clone());
        s.chat_find_open = true;
        s.right_pane_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    // Open right pane (1150px cannot fit 2x420px + 280px -> split temporarily collapses).
    state.update(wb_vcx, |s, cx| {
        s.right_pane_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    assert!(
        state.read_with(wb_vcx, |s, _| s.split_chats.is_some() && s.chat_find_open),
        "S-111: temporary collapse must keep split_chats and chat_find_open intact"
    );
    // Close right pane -> split restores with Find still open and matching "xylophone".
    state.update(wb_vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_keystrokes("enter");
    draw_settle(wb_vcx);
    let restore_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });

    // Y3: clearing Find query leaves scroll in place (same as closing Find), and Enter on a
    // zero-match query cancels the queued jump so a later matching query never fires a stale jump.
    state.update(wb_vcx, |s, cx| {
        s.split_chats = None;
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    let before_clear_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    wb_vcx.simulate_keystrokes("backspace");
    draw_settle(wb_vcx);
    let after_clear_bounds = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    assert!(
        (f32::from(after_clear_bounds.top()) - f32::from(before_clear_bounds.top())).abs() <= 24.0,
        "Y3: clearing Find query must not jump back ({:?} vs {:?})",
        after_clear_bounds.top(),
        before_clear_bounds.top()
    );
    wb_vcx.simulate_keystrokes("z z z n o m a t c h enter");
    draw_settle(wb_vcx);
    wb_vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(600.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-25_000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(wb_vcx);
    let before_stale_check = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_keystrokes("x y l o p h o n e");
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    let after_stale_check = wb_vcx.read(|cx| {
        let views =
            sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
        views[0].1.read(cx).bounds()
    });
    assert!(
        (f32::from(after_stale_check.top()) - f32::from(before_stale_check.top())).abs() <= 24.0,
        "Y3: zero-match Enter must not leave a stale jump armed ({:?} vs {:?})",
        after_stale_check.top(),
        before_stale_check.top()
    );
    state.update(wb_vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);

    // X6 / S-117: clicking a workspace folder link when the right pane is closed (empty dir_cache)
    // must open the Files tree, expand ancestors, and render the nested file entry.
    let sub_dir = repo.join("nested").join("leaf");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::write(sub_dir.join("hello.rs"), "fn main() {}\n").unwrap();
    state.update(wb_vcx, |s, cx| {
        s.right_pane_open = false;
        s.split_chats = None;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.update(|_, cx| {
        sage_gpui::agent::md_links::handle_markdown_link_click("nested/leaf/", &state, cx);
    });
    for _ in 0..8 {
        wb_vcx.run_until_parked();
        draw_settle(wb_vcx);
        if wb_vcx
            .debug_bounds("rp-tree-entry-nested/leaf/hello.rs")
            .is_some()
        {
            break;
        }
    }
    assert!(
        state.read_with(wb_vcx, |s, _| {
            s.right_pane_open && s.right_pane_lens == sage_gpui::state::RightPaneLens::File
        }),
        "S-117: clicking a folder link must open the right-pane Files tree"
    );
    assert!(
        wb_vcx
            .debug_bounds("rp-tree-entry-nested/leaf/hello.rs")
            .is_some(),
        "S-117: opening a nested folder link with an empty dir_cache must expand ancestors and list hello.rs"
    );

    let measure_ref = |cx: &mut TestAppContext, width_px: f32, src: &str| -> (f32, f32) {
        struct RefMdView(
            f32,
            gpui::Entity<gpui_component::text::TextViewState>,
            std::rc::Rc<std::cell::Cell<Option<f32>>>,
        );
        impl gpui::Render for RefMdView {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let slot = self.2.clone();
                div()
                    .w(px(self.0))
                    .text_size(px(14.0))
                    .line_height(px(22.75))
                    .child(
                        gpui_component::text::TextView::new(&self.1)
                            .style(chat_text_view_style())
                            .on_reveal(move |b, _, _| slot.set(Some(f32::from(b.top())))),
                    )
            }
        }
        let processed = sage_gpui::agent::selectable_md::preprocess_chat_markdown(src);
        let line_top = std::rc::Rc::new(std::cell::Cell::new(None));
        let lt = line_top.clone();
        let (view, rvcx) = cx.add_window_view(move |_, cx| {
            RefMdView(
                width_px,
                cx.new(|cx| gpui_component::text::TextViewState::markdown(&processed, cx)),
                lt,
            )
        });
        draw_settle(rvcx);
        let tv = view.read_with(rvcx, |v, _| v.1.clone());
        let range = tv.read_with(rvcx, |s, _| {
            let p = s
                .rendered_text()
                .as_str()
                .find("Workspace, editor")
                .unwrap();
            p..p + "Workspace, editor".len()
        });
        tv.update(rvcx, |s, cx| {
            let _ = s.reveal_range(range, cx);
        });
        draw_settle(rvcx);
        let b = tv.read_with(rvcx, |s, _| s.bounds());
        (
            f32::from(b.size.height),
            line_top.get().unwrap() - f32::from(b.top()),
        )
    };

    let (ref_wide_h, sec5_rel_wide) =
        measure_ref(cx, f32::from(real_wide_bounds.size.width), &long_sections);
    assert!(
        (f32::from(real_wide_bounds.size.height) - ref_wide_h).abs() < 0.5,
        "V4: transcript layout height ({}) must be pixel-identical to unsplit TextView ({ref_wide_h})",
        f32::from(real_wide_bounds.size.height)
    );
    let top_wide = f32::from(real_wide_bounds.top()) + sec5_rel_wide;
    let (_, sec5_rel_small) =
        measure_ref(cx, f32::from(real_small_bounds.size.width), &long_sections);
    let sec5_top_small = f32::from(real_small_bounds.top()) + sec5_rel_small;
    assert!(
        (sec5_top_small - top_wide).abs() <= 24.0,
        "X1: small resize 1200px -> 1100px must keep section 5 anchored within <=24px: before={top_wide}, after={sec5_top_small}"
    );
    let top_wide_2 = f32::from(real_wide_bounds_2.top()) + sec5_rel_wide;
    let find_top = f32::from(find_wide_bounds.top()) + sec5_rel_wide;
    assert!(
        find_top > 0.0 && find_top < 600.0,
        "L6 + Live P3: reopening Find selects old query and immediate first Enter reveals section 5, got top={find_top}"
    );
    let (_, sec5_rel_find_narrow) = measure_ref(
        cx,
        f32::from(find_resized_bounds.size.width),
        &long_sections,
    );
    let find_resized_top = f32::from(find_resized_bounds.top()) + sec5_rel_find_narrow;
    // Find places the match in the upper third (~200px, ~120px below viewport top), so the ~120px
    // of text above it wraps by ~2 lines when width shrinks 1200 -> 520; it must stay in view and
    // never jump to the bottom (which would be thousands of px away).
    assert!(
        find_resized_top > 0.0
            && find_resized_top < 400.0
            && (find_resized_top - find_top).abs() <= 64.0,
        "Live P2: resizing after Find jump must hold section 5 (before={find_top}, after={find_resized_top})"
    );
    let post_close_520_top = f32::from(after_close_520_bounds.top()) + sec5_rel_find_narrow;
    let post_close_top = f32::from(post_close_find_bounds.top()) + sec5_rel_wide;
    assert!(
        post_close_top > 0.0 && post_close_top < 400.0 && (post_close_top - find_top).abs() <= 64.0,
        "Live P2: closing Find after jump + resizing must stay at section 5, not jump to bottom (before={find_top}, at_520_after_close={post_close_520_top}, after_1200={post_close_top})"
    );
    let (_, sec5_rel_narrow) =
        measure_ref(cx, f32::from(real_narrow_bounds.size.width), &long_sections);
    let sec5_top_narrow = f32::from(real_narrow_bounds.top()) + sec5_rel_narrow;
    assert!(
        (sec5_top_narrow - top_wide_2).abs() <= 24.0,
        "V4: resizing 1200px -> 520px must keep section 5 anchored within 1 line (<=24px): before={top_wide_2}, after={sec5_top_narrow}"
    );
    let sec5_after_notify = narrow_top_after_notify + sec5_rel_narrow;
    assert!(
        (sec5_after_notify - sec5_top_narrow).abs() <= 2.0,
        "V4: width change while scrolled up must never re-engage follow-bottom (before={sec5_top_narrow}, after={sec5_after_notify})"
    );
    let (_, sec5_rel_restore) =
        measure_ref(cx, f32::from(restore_bounds.size.width), &long_sections);
    let sec5_after_restore = f32::from(restore_bounds.top()) + sec5_rel_restore;
    assert!(
        sec5_after_restore > 0.0 && sec5_after_restore < 640.0,
        "S-111: Find query must survive split collapse/restore and still jump to section 5, got top={sec5_after_restore}"
    );
    let _ = std::fs::remove_dir_all(&base);
}
