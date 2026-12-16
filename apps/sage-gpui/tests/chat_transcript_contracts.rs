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
use sage_gpui::agent::artifact_surface::merge_chat_artifacts;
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
    assert!(merge_chat_artifacts(&[], Some(&ordinary), &[], &[]).is_empty());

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
            merge_chat_artifacts(&[], Some(&partial_only), &[], &[]).is_empty(),
            "aborted turn partial prose/unclosed fence ({state:?}, {reason:?}) must produce no artifacts"
        );
        let with_completed_artifacts = loaded_from(vec![make_turn(
            state,
            reason,
            vec![make_item(1, plan_item()), make_item(2, mermaid_text())],
        )]);
        let kinds: Vec<&'static str> =
            merge_chat_artifacts(&[], Some(&with_completed_artifacts), &[], &[])
                .into_iter()
                .map(|a| a.kind)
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
    let kinds: Vec<&'static str> = merge_chat_artifacts(&[], Some(&explicit), &[], &[])
        .into_iter()
        .map(|a| a.kind)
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
    let tv_bounds = |vcx: &gpui::VisualTestContext| {
        vcx.read(|cx| {
            let views =
                sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
            assert_eq!(
                views.len(),
                1,
                "V4: ordinary long Markdown must render as one unsplit TextView"
            );
            views[0].1.read(cx).bounds()
        })
    };
    let set_width = |vcx: &mut gpui::VisualTestContext, w: f32| {
        wb_host.update(vcx, |h, cx| {
            h.width = w;
            cx.notify();
        });
        draw_settle(vcx);
    };
    let wheel_y = |vcx: &mut gpui::VisualTestContext, x: f32, dy: f32| {
        vcx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(x), px(320.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(dy))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        draw_settle(vcx);
    };
    let set_find = |vcx: &mut gpui::VisualTestContext, open: bool| {
        state.update(vcx, |s, cx| {
            s.chat_find_open = open;
            cx.notify();
        });
        draw_settle(vcx);
    };

    // V4 + X1: Scroll up to section 5, test small resize (1200 -> 1100) + follow-bottom resume,
    // then test large reflow (1200 -> 520) + follow-bottom stays off on notify.
    let initial_tv_bounds = tv_bounds(wb_vcx);
    let cur_scroll_y = (80.0 - f32::from(initial_tv_bounds.top())).max(0.0);
    let scroll_up_px =
        (cur_scroll_y - f32::from(initial_tv_bounds.size.height) * 0.50 + 42.0).max(120.0);
    wheel_y(wb_vcx, 600.0, scroll_up_px);
    let real_wide_bounds = tv_bounds(wb_vcx);
    set_width(wb_vcx, 1100.0);
    let real_small_bounds = tv_bounds(wb_vcx);
    wheel_y(wb_vcx, 550.0, -25_000.0);
    set_width(wb_vcx, 520.0);
    let bottom_after_small_resume = f32::from(tv_bounds(wb_vcx).bottom());
    assert!(
        bottom_after_small_resume <= 760.0,
        "X1: scrolling to bottom after small resize must resume follow-bottom (tv bottom={bottom_after_small_resume})"
    );
    set_width(wb_vcx, 1200.0);
    wheel_y(wb_vcx, 600.0, scroll_up_px);
    let real_wide_bounds_2 = tv_bounds(wb_vcx);
    set_width(wb_vcx, 520.0);
    let real_narrow_bounds = tv_bounds(wb_vcx);
    state.update(wb_vcx, |s, cx| {
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    draw_settle(wb_vcx);
    let narrow_top_after_notify = f32::from(tv_bounds(wb_vcx).top());

    // U6-L6 + Live P3 + Live P2: reopen Find selects old query, immediate first Enter jumps,
    // and resizing after Find jump (open and closed) holds section 5.
    set_width(wb_vcx, 1200.0);
    wheel_y(wb_vcx, 600.0, -25_000.0);
    set_find(wb_vcx, true);
    wb_vcx.simulate_keystrokes("s e c t i o n");
    draw_settle(wb_vcx);
    set_find(wb_vcx, false);
    set_find(wb_vcx, true);
    wb_vcx.simulate_keystrokes("x y l o p h o n e");
    wb_vcx.simulate_keystrokes("enter");
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    let find_wide_bounds = tv_bounds(wb_vcx);
    set_width(wb_vcx, 520.0);
    let find_resized_bounds = tv_bounds(wb_vcx);
    set_find(wb_vcx, false);
    let after_close_520_bounds = tv_bounds(wb_vcx);
    set_width(wb_vcx, 1200.0);
    let post_close_find_bounds = tv_bounds(wb_vcx);

    // U6-S111: Split chats with Find open -> collapse split via right pane -> restore split.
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
    state.update(wb_vcx, |s, cx| {
        s.right_pane_open = true;
        cx.notify();
    });
    draw_settle(wb_vcx);
    assert!(
        state.read_with(wb_vcx, |s, _| s.split_chats.is_some() && s.chat_find_open),
        "S-111: temporary collapse must keep split_chats and chat_find_open intact"
    );
    state.update(wb_vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wb_vcx.simulate_keystrokes("enter");
    draw_settle(wb_vcx);
    let restore_bounds = tv_bounds(wb_vcx);

    // Y3 (W5): real reproducers that fail on the Wave 28 base:
    // (a) jump via Find from bottom to section 5, then clear the query WITHOUT closing/reopening
    //     Find -> scroll must stay at section 5 (base's restore_pre_find_scroll jumped back).
    // (b) press Enter on a zero-match query, keep Find open with the same query, scroll to bottom,
    //     then stream/update turn content containing that query -> no stale jump fires.
    state.update(wb_vcx, |s, cx| {
        s.split_chats = None;
        s.chat_find_open = false;
        cx.notify();
    });
    draw_settle(wb_vcx);
    wheel_y(wb_vcx, 600.0, -25_000.0);
    let pre_find_top = f32::from(tv_bounds(wb_vcx).top());
    set_find(wb_vcx, true);
    wb_vcx.simulate_keystrokes("x y l o p h o n e enter");
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    let jumped_top = f32::from(tv_bounds(wb_vcx).top());
    assert!(
        (jumped_top - pre_find_top).abs() > 150.0,
        "Y3 setup: Find jump must move away from pre-Find bottom ({pre_find_top} -> {jumped_top})"
    );
    wb_vcx.simulate_keystrokes(
        "backspace backspace backspace backspace backspace backspace backspace backspace backspace",
    );
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    let after_clear_top = f32::from(tv_bounds(wb_vcx).top());
    assert!(
        (after_clear_top - jumped_top).abs() <= 24.0
            && (after_clear_top - pre_find_top).abs() > 100.0,
        "Y3: clearing Find query without reopening must keep jumped position (pre={pre_find_top}, jumped={jumped_top}, after={after_clear_top})"
    );
    wb_vcx.simulate_keystrokes("z z z n o m a t c h enter");
    wb_vcx
        .background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    draw_settle(wb_vcx);
    wheel_y(wb_vcx, 600.0, -25_000.0);
    let before_late_match_top = f32::from(tv_bounds(wb_vcx).top());
    let updated_with_match = long_sections.replacen("Architecture", "zzznomatch", 1);
    state.update(wb_vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid_a) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            items[0].content = ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new("text", updated_with_match.clone()).unwrap(),
                phase: None,
            };
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    draw_settle(wb_vcx);
    let after_late_match_top = f32::from(tv_bounds(wb_vcx).top());
    assert!(
        (after_late_match_top - before_late_match_top).abs() <= 24.0,
        "Y3: zero-match Enter must not leave a stale jump armed when matching text arrives (before={before_late_match_top}, after={after_late_match_top})"
    );
    // Restore original text before reference layout measurements below.
    state.update(wb_vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid_a) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            items[0].content = ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new("text", long_sections.clone()).unwrap(),
                phase: None,
            };
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    draw_settle(wb_vcx);
    set_find(wb_vcx, false);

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
            s.right_pane_open && s.right_pane_lens == sage_gpui::state::RightPaneLens::Files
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

#[gpui::test]
fn s1_wheel_down_over_diagrams_with_changing_heights_never_jumps_back_up(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{IntoElement, ParentElement as _, Styled as _, div};
    use sage_acp_protocol::contract::SafeText;
    use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectionScope};
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::LoadedChat;
    use sage_ui_model::ChatViewModelCache;
    use uuid::Uuid;

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-s1-scroll-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let cid = rt.create_chat(&proj.id).unwrap();
    let mut page = rt.load_chat_page(&proj.id, &cid).unwrap();
    let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let item_id = SageItemId::parse(Uuid::new_v4().to_string()).unwrap();
    let uniq = Uuid::new_v4();
    let para = "Architectural flow detail spanning several wrapped sentences so scrolling traverses real multi-line prose around embedded diagrams. ".repeat(5);
    let diagram_md = format!(
        "## Intro\n\n{para}\n\n{para}\n\n```mermaid\nflowchart TD\n  A[Prompt {uniq}] --> B[Router]\n  B --> C[Store]\n  C --> D[Projection]\n  D --> E[Render]\n```\n\n## Stage Two\n\n{para}\n\n{para}\n\n```mermaid\nsequenceDiagram\n  participant User\n  participant Pane\n  participant Store\n  participant Harness\n  User->>Pane: Submit {uniq}\n  Pane->>Store: Persist\n  Store->>Harness: Dispatch\n  Harness-->>Pane: Stream\n```\n\n## Stage Three\n\n{para}\n\n{para}\n\n```mermaid\nflowchart TD\n  P[Event {uniq}] --> Q[Reducer]\n  Q --> R[Layout]\n  R --> S[Paint]\n```\n\n## Tail\n\n{para}\n\n{para}\n\n{para}\n"
    );
    page.turns = BoundedVec::new(
        "turns",
        vec![TurnProjection {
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
            updated_at: 12_000,
            terminal_at: Some(12_000),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new(
                "items",
                vec![ItemProjection {
                    id: item_id.clone(),
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sid,
                    turn_id: tid,
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: 1,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    revision: EntityRevision::new(1).unwrap(),
                    created_at: 1_000,
                    updated_at: 12_000,
                    terminal_at: Some(12_000),
                    tool_state: None,
                    content: ItemContent::Text {
                        role: TextRole::Assistant,
                        text: SafeText::new("text", diagram_md).unwrap(),
                        phase: None,
                    },
                }],
            )
            .unwrap(),
            activities: BoundedVec::new("acts", Vec::new()).unwrap(),
            browser_operations: BoundedVec::new("ops", Vec::new()).unwrap(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        }],
    )
    .unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    struct S1Host(gpui::Entity<sage_gpui::shell::WorkbenchView>);
    impl gpui::Render for S1Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().w(px(900.0)).h(px(560.0)).child(self.0.clone())
        }
    }
    let st_win = state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| {
        S1Host(cx.new(|cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx)))
    });
    let draw_one = |vcx: &mut gpui::VisualTestContext| {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    };
    let draw_step = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            draw_one(vcx);
            vcx.run_until_parked();
        }
    };
    // Initial single frame without draining background tasks so diagrams start Pending and
    // settle into full rasterized heights mid-scroll rather than before scrolling begins.
    draw_one(vcx);

    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let top_seg_y = |vcx: &gpui::VisualTestContext| {
        vcx.read(|cx| {
            let views =
                sage_gpui::agent::RenderedFindRegistry::views_for_item(scope, item_id.as_str(), cx);
            assert!(
                views.len() >= 3,
                "S1: diagram-interleaved reply must split into multiple prose segments"
            );
            f32::from(views[0].1.read(cx).bounds().top())
        })
    };

    // Start at the top of the transcript without draining rasters, then wheel down step by step
    // while diagrams finish rasterizing (changing heights) and rapid double-wheel frames exercise
    // the real resize-anchor ProbeLine reveal path (no synthetic reveal_range injection).
    vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(450.0), px(280.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(40_000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_one(vcx);
    let start_top = top_seg_y(vcx);
    let mut prev_top = start_top;

    for step in 0..10 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(450.0), px(280.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        if step == 3 {
            // Two wheel events inside one frame trigger two real ProbeLine reveals on the next
            // paint pass (the production race where the second reveal fell through to Find reveal).
            vcx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(450.0), px(280.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-60.0))),
                modifiers: gpui::Modifiers::none(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
        }
        if step < 2 {
            draw_one(vcx);
        } else {
            draw_step(vcx);
        }
        let cur_top = top_seg_y(vcx);
        assert!(
            cur_top <= prev_top + 1.0,
            "S1: wheel-down step {step} jumped BACK UP (prev_top={prev_top}, cur_top={cur_top})"
        );
        prev_top = cur_top;
    }
    assert!(
        prev_top < start_top - 400.0,
        "S1: 10 wheel-down steps must advance monotonically down (start={start_top}, end={prev_top})"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn v1_wheel_up_prepend_and_wheel_down_evict_preserve_visual_anchor(cx: &mut TestAppContext) {
    use gpui::{IntoElement, ParentElement as _, Styled as _};
    use sage_acp_core::Prompt;
    use sage_acp_protocol::contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RuntimeEpoch,
        SafeText, SageChatId, SageProjectId,
    };
    use sage_acp_protocol::intent::{BindingId, CapabilitySnapshotV1, ExternalId};
    use sage_acp_protocol::lifecycle::{DeliveryState, TurnState};
    use sage_acp_store::{
        AcpStore as _, ActivateSessionCommand, CompleteActivationCommand, DatabaseAcpStore,
        PrepareTurnCommand, SendObservation, StartSessionCommand, StoreMutation,
        StoreMutationResult, TurnMutationCommand, open_migrated_database,
    };
    use sage_gpui::state::LoadedChat;
    use sage_ui_model::ChatViewModelCache;
    use uuid::Uuid;

    let base = std::env::temp_dir().join(format!("sage-v1-win-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let cid = rt.create_chat(&proj.id).unwrap();

    // Seed 150 real completed turns (8 SQLite pages of 20 turns > MAX_EARLIER_WINDOW_PAGES=6)
    // so wheeling UP triggers top-prepend + newer-page trim, and wheeling DOWN triggers top-evict.
    let db = open_migrated_database(
        &profile.join("sage.db"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap();
    let mut store = DatabaseAcpStore::new(db);
    let project_id = SageProjectId::parse(&proj.id).unwrap();
    let chat_id = SageChatId::parse(&cid).unwrap();
    let hex64 = "a".repeat(64);
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let mut proj_rev = ProjectionRevision::new(0).unwrap();
    let caps: CapabilitySnapshotV1 = serde_json::from_str(
        r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#,
    )
    .unwrap();

    let start_commit = store
        .commit(&[StoreMutation::StartSession(StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: proj_rev,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("b", "codex-app-server").unwrap(),
            binding_digest: hex64.clone(),
            harness_version: Some(SafeText::new("v", "1.0.0").unwrap()),
            model_id: None,
            now_millis: 10,
        })])
        .unwrap();
    proj_rev = start_commit.projection_revision;
    let session_id = match &start_commit.results[0] {
        StoreMutationResult::Session(s) => s.session_id.clone(),
        other => panic!("unexpected start result: {other:?}"),
    };
    let _act_commit = store
        .commit(&[StoreMutation::ActivateSession(ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: proj_rev,
            client_intent_id: ClientIntentId::new(),
            session_id: session_id.clone(),
            runtime_epoch,
            artifact_digest: hex64.clone(),
            now_millis: 11,
        })])
        .unwrap();
    let comp_commit = store
        .commit(&[StoreMutation::CompleteActivation(
            CompleteActivationCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                external_session_id: ExternalId::new("ext", "ext-v1").unwrap(),
                binding_digest: hex64.clone(),
                artifact_digest: hex64,
                capabilities_json: serde_json::to_string(&caps).unwrap(),
                now_millis: 12,
            },
        )])
        .unwrap();
    proj_rev = comp_commit.projection_revision;

    let mut turn_ids: Vec<String> = Vec::with_capacity(150);
    for idx in 1..=150_i64 {
        let prompt = Prompt::new(
            "prompt",
            format!(
                "Turn {idx:03}: real history message for scrolling continuity verification across paginated SQLite pages."
            ),
        )
        .unwrap();
        let prep = store
            .commit(&[StoreMutation::PrepareTurn(PrepareTurnCommand {
                project_id: project_id.clone(),
                project_generation: ProjectGeneration::new(1).unwrap(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
                expected_projection_revision: proj_rev,
                client_intent_id: ClientIntentId::new(),
                prompt,
                now_millis: 100 + idx * 10,
            })])
            .unwrap();
        let prepared = match &prep.results[0] {
            StoreMutationResult::Prepared(p) => p.clone(),
            other => panic!("unexpected prepare result: {other:?}"),
        };
        turn_ids.push(prepared.turn_id.as_str().to_owned());
        let mk_cmd = |rev: u64, ts: i64| TurnMutationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch,
            turn_id: prepared.turn_id.clone(),
            expected_revision: EntityRevision::new(rev).unwrap(),
            now_millis: ts,
        };
        let rev = prepared.turn_revision.get();
        store
            .commit(&[StoreMutation::BeginSend(mk_cmd(rev, 101 + idx * 10))])
            .unwrap();
        store
            .commit(&[StoreMutation::ObserveSend {
                command: mk_cmd(rev + 1, 102 + idx * 10),
                observation: SendObservation::Correlated,
                terminal_reason: None,
            }])
            .unwrap();
        let done = store
            .commit(&[StoreMutation::TurnTerminal {
                command: mk_cmd(rev + 2, 105 + idx * 10),
                terminal: TurnState::Completed,
                delivery: DeliveryState::Correlated,
            }])
            .unwrap();
        proj_rev = done.projection_revision;
    }

    let page = rt.load_chat_page(&proj.id, &cid).unwrap();
    assert!(
        page.next_cursor.is_some(),
        "V1: seeded 150-turn chat must paginate with next_cursor"
    );
    let page1_len = page.turns.as_slice().len();
    assert!(page1_len >= 5, "V1: page 1 has turns");
    let page1_oldest_turn_id = page.turns.as_slice()[page1_len - 1].id.as_str().to_owned();
    let page1_anchor_turn_id = page.turns.as_slice()[page1_len - 4].id.as_str().to_owned();
    let page2_turn_id = turn_ids[turn_ids.len() - page1_len - 1].clone();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    struct V1Host(gpui::Entity<sage_gpui::shell::WorkbenchView>);
    impl gpui::Render for V1Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            gpui::div().w(px(900.0)).h(px(520.0)).child(self.0.clone())
        }
    }
    let st_win = state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| {
        V1Host(cx.new(|cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx)))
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
    draw_settle(vcx);

    let mut sel_cache: std::collections::HashMap<String, &'static str> =
        std::collections::HashMap::new();
    let mut turn_y = |vcx: &mut gpui::VisualTestContext, tid: &str| {
        let sel = *sel_cache
            .entry(tid.to_owned())
            .or_insert_with(|| Box::leak(format!("turn-row-{tid}").into_boxed_str()));
        vcx.debug_bounds(sel).map(|b| f32::from(b.origin.y))
    };

    // 1. Wheel UP until just before the 160px top-load threshold, then cross it and fire an
    //    in-flight wheel-up tick AFTER the SQLite load queues AfterTopPrepend and BEFORE
    //    on_next_frame applies it — verifying BOTH active-lock continuity and in-flight delta.
    for _ in 0..40 {
        if turn_y(vcx, &page1_oldest_turn_id).is_some_and(|y| y >= -260.0) {
            break;
        }
        vcx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(450.0), px(260.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(120.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    }
    assert!(
        turn_y(vcx, &page2_turn_id).is_none(),
        "V1: page 2 should not have pre-loaded before crossing the 160px threshold"
    );
    let before_prepend_y = turn_y(vcx, &page1_anchor_turn_id)
        .expect("V1: page 1 anchor turn must be rendered before prepend");
    let oldest_before = turn_y(vcx, &page1_oldest_turn_id);
    // Tick 1 crosses the 160px threshold -> starts background page-2 load.
    vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(450.0), px(260.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(140.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    // Complete SQLite page-2 load -> queues AfterTopPrepend + on_next_frame (not yet flushed).
    vcx.run_until_parked();
    // Tick 2 arrives IN-FLIGHT between AfterTopPrepend queueing and on_next_frame running.
    vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(450.0), px(260.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(90.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(vcx);
    let oldest_after = turn_y(vcx, &page1_oldest_turn_id);
    assert!(
        turn_y(vcx, &page2_turn_id).is_some(),
        "V1: wheeling up must load page 2 into the transcript (oldest_before={oldest_before:?}, oldest_after={oldest_after:?}, page1_len={page1_len})"
    );
    let after_prepend_y = turn_y(vcx, &page1_anchor_turn_id)
        .expect("V1: page 1 anchor turn must stay mounted after page 2 prepend");
    // T6: anchor moves by ~140 + 90 = ~230px (preserving the 90px in-flight wheel delta, never
    // jumping by a full ~1500px page height and never discarding the 90px tick back to ~140px).
    assert!(
        (after_prepend_y - before_prepend_y) <= 310.0
            && (after_prepend_y - before_prepend_y) >= 190.0,
        "V1/T6: top-prepend must preserve in-flight wheel delta without jump (before={before_prepend_y}, after={after_prepend_y})"
    );

    // 2. Keep wheeling UP through 6+ pages so newest pages are evicted past MAX_EARLIER_WINDOW_PAGES.
    for _ in 0..24 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(450.0), px(260.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(6_000.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        draw_settle(vcx);
        if vcx.debug_bounds("jump-latest-primary").is_some() {
            break;
        }
    }
    assert!(
        vcx.debug_bounds("jump-latest-primary").is_some(),
        "V1: scrolling up past MAX_EARLIER_WINDOW_PAGES must unload newest page and show jump-latest"
    );

    // 3. Wheel DOWN to the bottom reload threshold to trigger load_newer_turns -> AfterTopEvict
    //    while wheel-down lock is active; verify the visible anchor turn stays continuous (no jump).
    let mut visible_anchor: Option<(String, f32)> = None;
    for _ in 0..40 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(450.0), px(260.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-800.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        // Only scan the last 24 turns instead of all 150 on every scroll step (T7).
        if let Some(found) = turn_ids.iter().rev().take(24).find_map(|tid| {
            turn_y(vcx, tid)
                .filter(|y| (80.0..=440.0).contains(y))
                .map(|y| (tid.clone(), y))
        }) {
            visible_anchor = Some(found);
        }
        if vcx
            .debug_bounds("jump-latest-primary")
            .is_some_and(|b| f32::from(b.origin.y) < 620.0)
        {
            break;
        }
    }
    let (anchor_tid, before_evict_y) = visible_anchor.expect("V1: visible anchor before top-evict");
    // Trigger the bottom reload + top-evict inside the 250ms wheel-down window.
    vcx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(450.0), px(260.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw_settle(vcx);
    let after_evict_y = turn_y(vcx, &anchor_tid)
        .expect("V1: anchor turn near bottom must stay mounted after top-evict");
    // Without V1's fix, AfterTopEvict is rejected during active wheel-down so content jumps by
    // an entire evicted page (~1,500+ px). With V1's fix, displacement matches only the ~120 px wheel.
    assert!(
        (before_evict_y - after_evict_y).abs() <= 220.0,
        "V1: top-evict during active wheel-down jumped content (before={before_evict_y}, after={after_evict_y})"
    );

    // L4: clicking into the transcript focuses it; PageUp / PageDown / Home / End scroll it.
    vcx.simulate_click(gpui::point(px(450.0), px(220.0)), gpui::Modifiers::none());
    draw_settle(vcx);
    let y_before_pgup = turn_y(vcx, &anchor_tid).expect("L4: anchor mounted before PageUp");
    vcx.simulate_keystrokes("pageup");
    draw_settle(vcx);
    let y_after_pgup = turn_y(vcx, &anchor_tid);
    assert!(
        y_after_pgup.is_none_or(|y| y > y_before_pgup + 100.0),
        "L4: PageUp must scroll transcript upward (before={y_before_pgup}, after={y_after_pgup:?})"
    );
    vcx.simulate_keystrokes("end");
    draw_settle(vcx);
    let y_after_end = turn_y(vcx, &anchor_tid);
    assert!(
        y_after_end.is_some_and(|y| y <= y_before_pgup + 40.0),
        "L4: End must scroll back toward bottom (before={y_before_pgup}, after_end={y_after_end:?})"
    );
    vcx.simulate_keystrokes("home");
    draw_settle(vcx);
    let y_after_home = turn_y(vcx, &anchor_tid);
    let earliest_mounted_y = turn_ids
        .iter()
        .find_map(|tid| (tid != &anchor_tid).then(|| turn_y(vcx, tid)).flatten());
    assert!(
        y_after_home.is_none() || y_after_home.is_some_and(|y| y > y_before_pgup + 100.0),
        "L4: Home must scroll away from bottom anchor (after_home={y_after_home:?})"
    );
    assert!(
        earliest_mounted_y.is_some_and(|y| (-40.0..320.0).contains(&y)),
        "R9/L4: Home must bring the earliest mounted turn into the top of the viewport (earliest_mounted_y={earliest_mounted_y:?})"
    );
    vcx.simulate_keystrokes("pagedown");
    draw_settle(vcx);
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn wave38_owner_and_approval_contracts(cx: &mut gpui::TestAppContext) {
    use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageServerRequestId};
    use sage_acp_protocol::intent::{AlwaysAllowScope, PermissionOptionKind, ToolCategory};
    use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
    use sage_acp_store::ToolPresentation;

    let base = std::env::temp_dir().join(format!("sage-w38-{}", Uuid::new_v4()));
    let profile = base.join("profile");
    let ws = base.join("ws");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();
    let cid = rt.create_chat(&proj.id).unwrap();
    let template = rt.load_chat_page(&proj.id, &cid).unwrap();
    let pid_id = SageProjectId::parse(&proj.id).unwrap();
    let cid_id = SageChatId::parse(&cid).unwrap();
    let sid_id = SageAgentSessionId::parse("sess-w38").unwrap();
    let mk_item = |tid: &str,
                   id: &str,
                   ord: u64,
                   lifecycle: ItemLifecycle,
                   tool_state: Option<ToolState>,
                   content: ItemContent| ItemProjection {
        id: SageItemId::parse(id).unwrap(),
        project_id: pid_id.clone(),
        chat_id: cid_id.clone(),
        session_id: sid_id.clone(),
        turn_id: SageTurnId::parse(tid).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: ord,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1000 * ord as i64,
        updated_at: 1000 * ord as i64 + 3000,
        terminal_at: lifecycle.is_terminal().then_some(1000 * ord as i64 + 3000),
        tool_state,
        content,
    };
    let mk_turn = |tid: &str,
                   ord: u64,
                   state: TurnState,
                   reason: Option<TurnTerminalReason>,
                   items: Vec<ItemProjection>| TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: SageTurnId::parse(tid).unwrap(),
        session_id: sid_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: ord,
        state,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 10_000 * ord as i64,
        updated_at: 10_000 * ord as i64 + 5_000,
        terminal_at: state.is_terminal().then_some(10_000 * ord as i64 + 5_000),
        usage: None,
        terminal_reason: reason.map(|kind| TurnTerminalReasonProjection {
            kind,
            message: Some("Sign in required".to_owned()),
            remediation: None,
            resets_at_ms: None,
        }),
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::new("activities", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("browser_operations", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };

    // O3 + O4 + O5 + L-S1 + L-S5:
    let t1 = mk_turn(
        "t-w38-1",
        1,
        TurnState::Failed,
        Some(TurnTerminalReason::AuthRequired),
        vec![
            mk_item(
                "t-w38-1",
                "i-p1",
                1,
                ItemLifecycle::Completed,
                None,
                ItemContent::UserPrompt {
                    text: SafeText::new("prompt", "Explain turn.rs").unwrap(),
                },
            ),
            mk_item(
                "t-w38-1",
                "i-e1",
                2,
                ItemLifecycle::Completed,
                None,
                ItemContent::Error {
                    kind: None,
                    code: SafeText::new("code", "auth_required").unwrap(),
                    message: SafeText::new("err", "Not logged in. Please sign in.").unwrap(),
                    recoverable: true,
                    reason: None,
                },
            ),
        ],
    );
    let t2 = mk_turn(
        "t-w38-2",
        2,
        TurnState::Completed,
        None,
        vec![
            mk_item(
                "t-w38-2",
                "i-p2",
                1,
                ItemLifecycle::Completed,
                None,
                ItemContent::UserPrompt {
                    text: SafeText::new("prompt", "Explain turn.rs").unwrap(),
                },
            ),
            mk_item(
                "t-w38-2",
                "i-draft-plan-dup",
                2,
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                ItemContent::ToolCall {
                    presentation: ToolPresentation::Create {
                        label: SafeText::new("lbl", "Drafted plan").unwrap(),
                        resources: BoundedVec::default(),
                        additions: None,
                        deletions: None,
                        preview_hunk: None,
                    },
                    input_summary: None,
                    output_summary: None,
                },
            ),
            mk_item(
                "t-w38-2",
                "i-plan-done",
                3,
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                ItemContent::ToolCall {
                    presentation: ToolPresentation::SwitchMode {
                        label: SafeText::new("lbl", "Ready to code?").unwrap(),
                        mode_id: None,
                        mode_label: Some(SafeText::new("m", "Ready to code?").unwrap()),
                        plan_markdown: Some(SafeText::new("p", "# Plan\n- Step 1").unwrap()),
                    },
                    input_summary: None,
                    output_summary: None,
                },
            ),
            mk_item(
                "t-w38-2",
                "i-a2",
                4,
                ItemLifecycle::Completed,
                None,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("txt", "Done explaining.").unwrap(),
                    phase: None,
                },
            ),
        ],
    );
    let t3 = mk_turn(
        "t-w38-3",
        3,
        TurnState::Running,
        None,
        vec![
            mk_item(
                "t-w38-3",
                "i-p3",
                1,
                ItemLifecycle::Completed,
                None,
                ItemContent::UserPrompt {
                    text: SafeText::new("prompt", "Check files").unwrap(),
                },
            ),
            mk_item(
                "t-w38-3",
                "i-t3-1",
                2,
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                ItemContent::ToolCall {
                    presentation: ToolPresentation::Read {
                        label: SafeText::new("lbl", "Read turn.rs").unwrap(),
                        resources: BoundedVec::default(),
                        line_start: None,
                        line_end: None,
                    },
                    input_summary: None,
                    output_summary: None,
                },
            ),
            mk_item(
                "t-w38-3",
                "i-t3-nar",
                3,
                ItemLifecycle::Streaming,
                None,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("txt", "Checking return_banner.rs next...").unwrap(),
                    phase: None,
                },
            ),
            mk_item(
                "t-w38-3",
                "i-perm-hidden",
                4,
                ItemLifecycle::Streaming,
                None,
                ItemContent::PermissionRequest {
                    request_id: SageServerRequestId::parse("req-h1").unwrap(),
                    category: ToolCategory::Execute,
                    label: SafeText::new("lbl", "Run command").unwrap(),
                    summary: SafeText::new(
                        "sum",
                        "command hidden: contains content Sage will not display; review before approving",
                    )
                    .unwrap(),
                    source: sage_acp_store::PermissionRequestSource::Harness,
                    reason: None,
                    state: ServerRequestState::Asked,
                    offered_option_kinds: Some(
                        BoundedVec::new(
                            "opts",
                            vec![
                                PermissionOptionKind::AllowOnce,
                                PermissionOptionKind::RejectOnce,
                            ],
                        )
                        .unwrap(),
                    ),
                    always_allow_scopes: BoundedVec::<AlwaysAllowScope, 4>::default(),
                    accepts_deny_reason: true,
                    user_input: None,
                    answers: None,
                },
            ),
            mk_item(
                "t-w38-3",
                "i-plan-pending",
                5,
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                ItemContent::ToolCall {
                    presentation: ToolPresentation::SwitchMode {
                        label: SafeText::new("lbl", "Ready to code?").unwrap(),
                        mode_id: None,
                        mode_label: Some(SafeText::new("m", "Ready to code?").unwrap()),
                        plan_markdown: Some(SafeText::new("p", "# Pending Plan\n- Step A").unwrap()),
                    },
                    input_summary: None,
                    output_summary: None,
                },
            ),
        ],
    );
    let plan_perm_item = mk_item(
        "t-w38-3",
        "i-perm-plan-pending",
        6,
        ItemLifecycle::Streaming,
        None,
        ItemContent::PermissionRequest {
            request_id: SageServerRequestId::parse("req-plan1").unwrap(),
            category: ToolCategory::SwitchMode,
            label: SafeText::new("lbl", "Ready to code?").unwrap(),
            summary: SafeText::new("sum", "# Pending Plan\n- Step A").unwrap(),
            source: sage_acp_store::PermissionRequestSource::Harness,
            reason: None,
            state: ServerRequestState::Asked,
            offered_option_kinds: Some(
                BoundedVec::new(
                    "opts",
                    vec![
                        PermissionOptionKind::AllowOnce,
                        PermissionOptionKind::AllowAlways,
                        PermissionOptionKind::RejectOnce,
                    ],
                )
                .unwrap(),
            ),
            always_allow_scopes: BoundedVec::new(
                "scopes",
                vec![AlwaysAllowScope {
                    id: SafeText::new("id", "exit-plan-auto").unwrap(),
                    label: SafeText::new("lbl", "Start, auto-accept edits").unwrap(),
                }],
            )
            .unwrap(),
            accepts_deny_reason: true,
            user_input: None,
            answers: None,
        },
    );
    let worktree_perm_item = mk_item(
        "t-w38-3",
        "i-perm-worktree",
        7,
        ItemLifecycle::Streaming,
        None,
        ItemContent::PermissionRequest {
            request_id: SageServerRequestId::parse("req-wt1").unwrap(),
            category: ToolCategory::SwitchMode,
            label: SafeText::new("lbl", "Exit worktree").unwrap(),
            summary: SafeText::new("sum", "Leave temporary worktree").unwrap(),
            source: sage_acp_store::PermissionRequestSource::Harness,
            reason: None,
            state: ServerRequestState::Asked,
            offered_option_kinds: Some(
                BoundedVec::new(
                    "opts",
                    vec![
                        PermissionOptionKind::AllowOnce,
                        PermissionOptionKind::RejectOnce,
                    ],
                )
                .unwrap(),
            ),
            always_allow_scopes: BoundedVec::<AlwaysAllowScope, 4>::default(),
            accepts_deny_reason: false,
            user_input: None,
            answers: None,
        },
    );
    let mut page = template;
    page.turns = BoundedVec::new("turns", vec![t3, t2, t1]).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }

    assert!(
        vcx.debug_bounds("turn-row-t-w38-1").is_none(),
        "O4: retried failed turn must fold under the retry turn"
    );
    let retry_disc = vcx
        .debug_bounds("retry-attempts-t-w38-2")
        .expect("O4: retry turn must render '1 failed attempt' disclosure");
    vcx.simulate_click(retry_disc.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("err-auth-recovered-t-w38-1").is_some(),
        "O3: AuthRequired turn must collapse to recovered muted line once a later turn completed"
    );
    assert!(
        vcx.debug_bounds("turn-work-preview-t-w38-3").is_some(),
        "O5: running turn must render collapsed live work group with latest-action preview"
    );
    assert!(
        vcx.debug_bounds("perm-opt-deny-selected").is_some()
            && vcx.debug_bounds("perm-opt-allow-idle").is_some()
            && vcx.debug_bounds("perm-hidden-deny-warning").is_some(),
        "L-S1: hidden command approval must default selection to Deny with warning"
    );
    let write_in = vcx
        .debug_bounds("perm-writein-idle")
        .expect("L-S2: approval write-in input bounds");
    vcx.simulate_click(write_in.center(), gpui::Modifiers::none());
    vcx.simulate_input("use rg instead");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("perm-writein-selected").is_some()
            && vcx.debug_bounds("perm-opt-allow-idle").is_some()
            && vcx.debug_bounds("perm-opt-deny-idle").is_some(),
        "L-S2: typing in approval write-in must deselect all radio options and select write-in"
    );
    // R9/L-S2: Enter submits write-in through the real approval dispatch path (observed via toast).
    vcx.simulate_keystrokes("enter");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        state.read_with(vcx, |s, _| {
            s.toasts
                .iter()
                .any(|t| t.message.starts_with("Permission failed:"))
        }),
        "R9/L-S2: pressing Enter in approval write-in must invoke real resolve_permission handler"
    );
    // Z5: while ExitPlanMode approval is pending, Review plan card shows and duplicate transcript plan hides.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            items.retain(|it| it.id.as_str() != "i-perm-hidden");
            items.push(plan_perm_item);
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("perm-card-plan").is_some()
            && vcx
                .debug_bounds("transcript-plan-card-switch-primary-i-plan-pending")
                .is_none(),
        "Z5: transcript plan card must be suppressed while ExitPlanMode approval is still pending"
    );
    // R2 + Z6: once ExitPlanMode resolves with user feedback (`ResolvedDeclined` + `reason`) and a
    // non-plan SwitchMode (ExitWorktree) is pending, ExitWorktree renders as generic approval and
    // the resolved plan shows the user's feedback note beneath it.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            for it in &mut items {
                if it.id.as_str() == "i-perm-plan-pending"
                    && let ItemContent::PermissionRequest { state, reason, .. } = &mut it.content
                {
                    *state = ServerRequestState::ResolvedDeclined;
                    *reason = Some(SafeText::new("reason", "use rg instead").unwrap());
                }
            }
            items.push(worktree_perm_item);
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("perm-card-generic").is_some()
            && vcx.debug_bounds("perm-card-plan").is_none(),
        "R2: non-plan SwitchMode (ExitWorktree) must render as generic approval, never Review plan"
    );
    assert!(
        vcx.debug_bounds("transcript-plan-card-switch-primary-i-plan-pending")
            .is_some()
            && vcx.debug_bounds("plan-user-note-t-w38-3").is_some(),
        "Z6/R9: resolved plan card must render with the user's submitted feedback note below it"
    );
    // Z7: Codex foreground read-only Get-Content terminal is excluded from Overview Background Tasks,
    // while a real background dev server still renders. Open Overview first so its edge-triggered
    // refresh settles before injecting test terminal rows.
    state.update(vcx, |s, cx| {
        s.overlay = Some(sage_gpui::state::ActiveOverlay::Overview);
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    state.update(vcx, |s, cx| {
        s.overview_terminals_chat_id = Some(cid.clone());
        s.overview_terminals = vec![sage_acp_core::BackgroundTerminal {
            handle: "bg-1".into(),
            command: "Get-Content Cargo.toml".into(),
            cwd: None,
        }];
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("ov-bg-tasks-section").is_none(),
        "Z7: read-only foreground Codex Get-Content command must NOT show in Overview Background Tasks"
    );
    state.update(vcx, |s, cx| {
        s.overview_terminals = vec![sage_acp_core::BackgroundTerminal {
            handle: "bg-2".into(),
            command: "npm run dev".into(),
            cwd: None,
        }];
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("ov-bg-tasks-section").is_some(),
        "Z7: real background dev server must still render in Overview Background Tasks"
    );
    state.update(vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("transcript-plan-card-switch-primary-i-plan-done")
            .is_some(),
        "L-S5: approved SwitchMode plan markdown card must remain visible in transcript"
    );
    // R7: transitioning t3 from Running -> Completed keeps the 1-line preview visible with zero jump.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            turns[0].state = TurnState::Completed;
            turns[0].terminal_at = Some(35_000);
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("turn-work-preview-t-w38-3").is_some(),
        "R7/O5: completing a running turn must preserve the collapsed 1-line work preview"
    );
    // R9 (O3 negative case): unrecovered AuthRequired turn (no later completed turn) stays full banner.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let only_failed = loaded.page.turns.as_slice().last().cloned().unwrap();
            loaded.page.turns = BoundedVec::new("turns", vec![only_failed]).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("err-auth-recovered-t-w38-1").is_none(),
        "R9/O3: unrecovered AuthRequired turn must NOT collapse to recovered muted line"
    );
    let _ = std::fs::remove_dir_all(&base);
}
