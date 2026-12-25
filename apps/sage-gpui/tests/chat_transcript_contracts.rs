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
//! 11. A Thought whose summary is empty or redacted renders as a static row with no disclosure
//!     chevron or click target, while a Thought with a summary keeps its expand/collapse toggle.

use std::time::{Duration, Instant};

use gpui::{AbsoluteLength, AppContext as _, DefiniteLength, TestAppContext, px};
use gpui_component::ActiveTheme as _;
use gpui_component::text::TextViewState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode as M};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageTurnId,
};
use sage_acp_protocol::intent::ImageMediaType;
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
    AttachmentNameCache, PlanProceedGate, build_plan_proceed_prompt, clamp_prompt_preview,
    resolve_harness_switch_access_mode, should_show_plan_proceed,
};
use sage_gpui::agent::{
    CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX, CODE_BLOCK_HORIZONTAL_PADDING_PX,
    UserBubbleSegment, chat_text_view_style, code_block_corner_colors,
    count_user_bubble_find_matches, parse_user_bubble_segments,
};
use sage_gpui::runtime::{
    AttachmentNameStore, BackendEvent, BackendRuntime, MAX_REMEMBERED_IMAGE_NAMES,
    SendPromptRequest,
};
use sage_gpui::state::{LoadedChat, PermissionTarget, SentPrompt};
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
        cap(M::Ask, "Supervised", false),
    ];
    let codex_modes = vec![
        cap(M::ReadOnly, "Read-only", true),
        cap(M::WorkspaceWrite, "Workspace edits", false),
    ];

    let harness = |binding: &str, name: &str, modes| -> sage_domain::harness::HarnessDefinition {
        serde_json::from_value(serde_json::json!({
            "id":name,"name":name,"description":"","installState":"available","source":"curated",
            "transport":"acp","bindingId":binding,"accountModelDiscovery":false,
            "accessModes":modes,"versionChecking":false
        }))
        .unwrap()
    };
    let asking_codex_modes = [&codex_modes[..], &[cap(M::Auto, "Auto", false)]].concat();
    let claude = harness("claude-code-sdk", "Claude Code", claude_modes);
    let pi = harness("pi-rpc", "Pi", pi_modes);
    let codex = harness("codex-app-server", "Codex", codex_modes);
    let asking_codex = harness("codex-app-server", "Codex", asking_codex_modes);

    let keep = resolve_harness_switch_access_mode(M::Auto, Some(&claude));
    assert_eq!(keep.resolved_mode, M::Auto);
    assert!(!keep.changed);
    assert_eq!(keep.notice, None);

    let unprobed = resolve_harness_switch_access_mode(M::Auto, None);
    assert_eq!(unprobed.resolved_mode, M::Auto);
    assert!(!unprobed.changed);
    assert_eq!(unprobed.notice, None);

    let fallback_pi = resolve_harness_switch_access_mode(M::Auto, Some(&pi));
    assert_eq!(fallback_pi.resolved_mode, M::Ask);
    assert!(fallback_pi.changed);
    assert!(
        fallback_pi
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Supervised") && n.contains("Pi"))
    );

    let fallback_codex = resolve_harness_switch_access_mode(M::Auto, Some(&codex));
    assert_eq!(fallback_codex.resolved_mode, M::WorkspaceWrite);
    assert!(fallback_codex.changed);
    assert!(
        fallback_codex
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("Workspace edits") && n.contains("Codex"))
    );

    let never_chosen = resolve_harness_switch_access_mode(M::Auto, Some(&asking_codex));
    assert_eq!(never_chosen.resolved_mode, M::WorkspaceWrite);
    assert_eq!(
        never_chosen.notice.as_deref(),
        Some("Switched access to Workspace edits (choose Auto again for Codex)")
    );

    let mut unsandboxed = asking_codex;
    unsandboxed.access_modes[1].description = sage_acp_core::CODEX_REFUSES_EDITS.into();
    (unsandboxed.access_modes).push(cap(M::AcceptEdits, "Auto-accept edits", false));
    for chosen in [M::Auto, M::WorkspaceWrite] {
        let works = resolve_harness_switch_access_mode(chosen, Some(&unsandboxed));
        assert_eq!(works.resolved_mode, M::AcceptEdits);
    }
}

#[gpui::test]
fn code_block_copy_pill_reserves_slim_header_without_excess_right_padding(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let style = chat_text_view_style();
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

#[gpui::test]
fn code_wraps_in_its_box_while_drawings_and_tables_scroll_sideways(cx: &mut TestAppContext) {
    use gpui::{
        InteractiveElement as _, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Styled as _, div, point,
    };
    use sage_gpui::agent::selectable_md::{
        ActiveSelectionScope, ChatScopeSlot, SelectableMarkdown, SelectionScope,
    };
    use sage_gpui::mermaid::{MarkdownSegment, split_mermaid_blocks};

    const SCOPE: SelectionScope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let draw = |vcx: &mut gpui::VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    struct Boxes(Vec<(&'static str, String, bool)>);
    impl gpui::Render for Boxes {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .w(px(360.0))
                .children(self.0.iter().map(|(name, text, keep)| {
                    let view =
                        SelectableMarkdown::new(*name, text.clone(), SCOPE).keep_lines(*keep);
                    div().debug_selector(|| (*name).to_owned()).child(view)
                }))
        }
    }

    cx.update(gpui_component::init);
    let path = format!("~\\{}agent.exe", "AppData\\Local\\".repeat(12));
    let drawing = format!("```\n┌{0}┐\n└{0}┘\n```\n", "─".repeat(120));
    let reply = format!("Look:\n{drawing}Done\n");
    assert_eq!(
        split_mermaid_blocks(&reply),
        [
            MarkdownSegment::Prose("Look:\n".into()),
            MarkdownSegment::Drawing(drawing.clone()),
            MarkdownSegment::Prose("Done\n".into()),
        ]
    );
    let columns = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "last",
    ];
    let row = format!("|{}|\n", columns.join("|"));
    let table = format!("{row}|{}\n{row}", "---|".repeat(columns.len()));
    let fitted = format!("|a|b|c|\n|---|---|---|\n|1|2|`{path}`|\n");
    let boxes = vec![
        ("short", "```text\na\nb\n```\n".to_owned(), false),
        ("long", format!("```text\n{path}\n```\n"), false),
        ("drawing", drawing, true),
        ("table", table, false),
        ("fitted", fitted, false),
    ];
    let (_, vcx) = cx.add_window_view(|window, cx| {
        gpui_component::Root::new(cx.new(|_| Boxes(boxes)), window, cx)
    });
    draw(vcx);
    let bounds =
        ["short", "long", "drawing", "table", "fitted"].map(|name| vcx.debug_bounds(name).unwrap());
    let [short, long, drawing, table, fitted] = bounds;
    assert!(
        fitted.size.height > long.size.height + px(40.0),
        "{fitted:?} {long:?}"
    );
    assert!(long.size.height > short.size.height + px(40.0));
    assert!((drawing.size.height - short.size.height).abs() < px(4.0));

    let mut drag = |from, to| {
        vcx.simulate_mouse_move(from, None, Modifiers::default());
        vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        draw(vcx);
        vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        draw(vcx);
        vcx.update(|_, cx| ActiveSelectionScope::selected_text_in_scope(SCOPE, cx).0)
    };
    let copied = drag(
        long.origin + point(px(14.0), px(34.0)),
        long.bottom_right() - point(px(100.0), px(19.0)),
    );
    assert_eq!(copied, path);

    let scrollbar = table.bottom_left() + point(px(20.0), px(-36.0));
    drag(scrollbar, scrollbar + point(px(330.0), px(0.0)));
    let last_cell = table.top_right() + point(px(-20.0), px(20.0));
    let shown = drag(last_cell, last_cell - point(px(60.0), px(0.0)));
    assert!(!shown.is_empty() && "last".starts_with(&shown), "{shown}");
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
            vec!["Diagram"],
            "AA6: completed diagram must survive stop/fail while task-list Plan stays out of Artifacts ({state:?}, {reason:?})"
        );
    }

    // AA6: completed Mermaid, SVG, and ExtensionMessage ARE collected (never task-list "Plan" or "Doc").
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
    assert_eq!(kinds, vec!["Note", "Diagram", "Diagram"]);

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
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(cid_a.clone());
        s.sidebar_collapsed = true;
        // Pixel-anchored resize contract: keep the transcript viewport free of the Overview dock.
        s.overview_open = false;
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
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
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
        StoreMutationResult, TurnMutationCommand,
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
    let mut store = DatabaseAcpStore::new(rt.database().clone());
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
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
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
        y_after_home.is_none_or(|y| y > y_before_pgup + 100.0),
        "P3-16/L4: Home must move viewport upward from bottom anchor (before={y_before_pgup}, after_home={y_after_home:?})"
    );
    let home_earliest_y = earliest_mounted_y.expect("R9/L4: earliest turn mounted after Home");
    assert!(
        (-40.0..320.0).contains(&home_earliest_y),
        "R9/L4: Home must bring earliest mounted turn into top of viewport (y={home_earliest_y})"
    );
    vcx.simulate_keystrokes("pagedown");
    draw_settle(vcx);
    let after_pgdn_earliest = turn_ids
        .iter()
        .find_map(|tid| (tid != &anchor_tid).then(|| turn_y(vcx, tid)).flatten());
    assert!(
        after_pgdn_earliest.is_none_or(|y| y < home_earliest_y - 100.0),
        "P3-16/L4: PageDown must scroll transcript downward (home={home_earliest_y}, after_pgdn={after_pgdn_earliest:?})"
    );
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
                    presentation: ToolPresentation::Think {
                        label: SafeText::new("lbl", "Drafted plan").unwrap(),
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
                "i-plan-pending",
                2,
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
            mk_item(
                "t-w38-3",
                "i-t3-1",
                3,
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
                4,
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
                5,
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
                    reason: Some(
                        SafeText::new("reason", "retry without sandbox?\n".repeat(80)).unwrap(),
                    ),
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
                    is_plan_approval: false,
                    user_deny_note: None,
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
            state: ServerRequestState::Received,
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
            always_allow_scopes: BoundedVec::<AlwaysAllowScope, 4>::default(),
            accepts_deny_reason: true,
            user_input: None,
            answers: None,
            is_plan_approval: true,
            user_deny_note: None,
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
            is_plan_approval: false,
            user_deny_note: None,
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
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(gpui::px(1280.0), gpui::px(960.0)));
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }

    assert!(
        vcx.debug_bounds("turn-row-t-w38-1").is_none(),
        "O4: retried failed turn must fold under the retry turn"
    );
    // Scroll up inside the transcript so `retry-attempts-t-w38-2` is inside the visible viewport.
    if let Some(scope) = vcx.debug_bounds("chat-scope-primary") {
        vcx.simulate_event(gpui::ScrollEvent {
            position: scope.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(400.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: Default::default(),
        });
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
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
    let reason = vcx
        .debug_bounds("perm-reason")
        .expect("the reason is shown");
    assert!(reason.size.height <= px(72.0), "a long reason scrolls");
    state.update(vcx, |s, cx| {
        let loaded = s.chat_pages.get_mut(&cid).unwrap();
        let mut turns = loaded.page.turns.as_slice().to_vec();
        let mut items = turns[0].items.as_slice().to_vec();
        let item = items
            .iter_mut()
            .find(|it| it.id.as_str() == "i-perm-hidden")
            .unwrap();
        item.id = SageItemId::parse("i-perm-partly").unwrap();
        let ItemContent::PermissionRequest {
            summary,
            offered_option_kinds,
            always_allow_scopes,
            ..
        } = &mut item.content
        else {
            panic!("a permission request");
        };
        let shown = format!("{}[redacted]", "Write-Output one\n".repeat(20));
        *summary = SafeText::new("sum", shown).unwrap();
        *offered_option_kinds = None;
        *always_allow_scopes = BoundedVec::new(
            "scopes",
            vec![AlwaysAllowScope {
                id: SafeText::new("id", "session").unwrap(),
                label: SafeText::new(
                    "label",
                    "Yes, and don't ask again for this command this session, ".repeat(2),
                )
                .unwrap(),
            }],
        )
        .unwrap();
        turns[0].items = BoundedVec::new("items", items).unwrap();
        loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
        loaded.view = loaded.cache.apply_page(&loaded.page).clone();
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    vcx.simulate_window_resize(wh, gpui::size(px(720.0), px(600.0)));
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    assert!(vcx.debug_bounds("perm-hidden-deny-warning").is_some());
    assert!(vcx.debug_bounds("perm-opt-deny-selected").is_some());
    assert!(vcx.debug_bounds("perm-opt-allow-idle").is_none());
    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.simulate_keystrokes("up");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let show_all = vcx.debug_bounds("perm-opt-show-all-selected").unwrap();
    vcx.simulate_click(show_all.center(), gpui::Modifiers::none());
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    let deny = vcx.debug_bounds("perm-opt-deny-selected").unwrap();
    let always = vcx.debug_bounds("perm-opt-always-0-idle").unwrap();
    let write_in = vcx.debug_bounds("perm-writein-idle").unwrap();
    let actions = vcx.debug_bounds("perm-actions").unwrap();
    assert!(always.size.height > px(32.0), "a long choice wraps");
    assert!(always.right() <= px(720.0) && always.bottom() <= deny.top());
    assert!(deny.bottom() <= write_in.top() && write_in.bottom() <= actions.bottom());
    assert!(actions.bottom() <= px(600.0), "Submit stays in the window");
    vcx.simulate_window_resize(wh, gpui::size(px(1280.0), px(960.0)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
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
        "L-S2: typing in approval write-in must deselect every answer and select write-in"
    );
    // R9/L-S2: Enter submits write-in through the real approval dispatch path (observed via toast).
    vcx.simulate_keystrokes("enter");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        state.read_with(vcx, |s, _| {
            s.toasts
                .iter()
                .any(|t| t.message.starts_with("Your answer wasn't sent"))
        }),
        "R9/L-S2: pressing Enter in approval write-in must invoke real resolve_permission handler"
    );
    // Z5: while ExitPlanMode approval is pending, Review plan card shows and duplicate transcript plan hides.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            items.retain(|it| it.id.as_str() != "i-perm-partly");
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
    // BB3 + R2 + AA1 + AA3: a harness-authored `reason` on a declined permission must NEVER render
    // as `"You: …"`; ONLY `user_deny_note` on the plan's own request renders `plan-user-note-...`.
    // Also a non-plan SwitchMode (ExitWorktree) renders as generic approval.
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            for it in &mut items {
                if it.id.as_str() == "i-perm-plan-pending"
                    && let ItemContent::PermissionRequest { state, reason, .. } = &mut it.content
                {
                    *state = ServerRequestState::ResolvedDeclined;
                    *reason = Some(SafeText::new("reason", "Blocked path: harness text").unwrap());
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
            && vcx.debug_bounds("plan-user-note-i-plan-pending").is_none(),
        "BB3: harness-authored PermissionRequest.reason must NEVER render as a user feedback note"
    );
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            let mut turns = loaded.page.turns.as_slice().to_vec();
            let mut items = turns[0].items.as_slice().to_vec();
            for it in &mut items {
                if it.id.as_str() == "i-perm-plan-pending"
                    && let ItemContent::PermissionRequest { user_deny_note, .. } = &mut it.content
                {
                    *user_deny_note =
                        Some(SafeText::new("userDenyNote", "use rg instead").unwrap());
                }
            }
            let declined = items.iter().find(|it| it.id.as_str() == "i-plan-pending");
            let mut revised = declined.unwrap().clone();
            revised.id = SageItemId::parse("i-plan-revised").unwrap();
            items.push(revised);
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("plan-user-note-i-plan-pending").is_some(),
        "BB3/Z6: persisted user_deny_note on the plan request must render beneath the resolved plan"
    );
    assert!(
        vcx.debug_bounds("transcript-plan-card-switch-primary-i-plan-revised")
            .is_some()
            && vcx.debug_bounds("plan-user-note-i-plan-revised").is_none(),
        "the note stands only under the plan it declined"
    );
    // BB7: read-only background terminals (e.g. `tail -f`, `Get-Content -Wait`) are NOT filtered
    // by UI heuristics; the Codex binding excludes active foreground processIds instead.
    state.update(vcx, |s, cx| {
        s.set_overview_open(true, cx);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    state.update(vcx, |s, cx| {
        s.overview_terminals_chat_id = Some(cid.clone());
        s.overview_terminals = vec![sage_acp_core::BackgroundTerminal {
            handle: "bg-1".into(),
            command: "tail -f server.log".into(),
            cwd: None,
        }];
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("ov-bg-tasks-section").is_some(),
        "BB7: read-only background terminal (tail -f) must remain visible in Overview"
    );
    state.update(vcx, |s, cx| {
        s.set_overview_open(false, cx);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("transcript-plan-card-switch-primary-i-plan-done")
            .is_some()
            && vcx
                .debug_bounds("turn-work-hdr:closed:Worked for 5s")
                .is_none(),
        "L-S5/R6/P3-16: approved SwitchMode plan card must render while redundant 'Drafted plan' work row is suppressed"
    );
    // BB20 + AA4: transitioning t3 from Running -> Completed hides the live preview row.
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
        vcx.debug_bounds("turn-work-preview-t-w38-3").is_none(),
        "BB20/AA4: completed turn must not render the live work preview row"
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

#[gpui::test]
fn h1_and_h3_fork_rewind_capability_matrix_and_outdated_prompt_contracts(
    cx: &mut gpui::TestAppContext,
) {
    use sage_acp_protocol::intent::{RewindCapability, RewindEffects, RewindTargets};
    use sage_domain::harness::{HarnessDefinition, HarnessTransport, HarnessUnavailableReason};
    use sage_gpui::agent::{
        TurnActionInput, TurnMessageActions, outdated_harness_prompt_for,
        resolve_turn_message_actions,
    };

    // H1 + P1-2 + CC6 + P3-1 + P3-3: contract checks for turn-action capability gating.
    let claude_326 = RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: true,
            file_preview: true,
        },
        targets: RewindTargets::AnyUserMessage,
        fork_at: true,
        on_resume: true,
        runtime_checkpoint: false,
        fork_latest: false,
    };
    let claude_no_preview = RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: true,
            file_preview: false,
        },
        ..claude_326
    };
    let acp_cap = RewindCapability::latest_fork(false);
    let base_in = TurnActionInput {
        rewind: claude_326,
        turn_has_target: true,
        next_turn_has_target: true,
        turn_in_current_session: true,
        turn_state: TurnState::Completed,
        turn_is_latest: true,
        turn_has_file_changes: true,
        turn_has_command_changes: false,
        session_is_hot: true,
        session_can_resume: true,
        harness_available: true,
        parent_chat_exists: true,
        in_flight: false,
        chat_running: false,
        read_only: false,
        turns_removed: 1,
    };
    assert_eq!(
        resolve_turn_message_actions(base_in),
        TurnMessageActions {
            can_fork: true,
            fork_disabled_reason: None,
            can_rewind_conversation: true,
            rewind_disabled_reason: None,
            can_rewind_files: true,
            files_stay_changed: false,
            retry_uses_rewind: true,
            turns_removed: 1,
            in_flight: false,
        },
        "H1: latest hot Claude turn with file changes enables fork, file rewind, and rewind-retry"
    );
    assert!(
        !resolve_turn_message_actions(TurnActionInput {
            turn_is_latest: false,
            next_turn_has_target: false,
            ..base_in
        })
        .can_fork,
        "P3-3: non-latest fork requires next turn target when fork_at needs a boundary target"
    );
    assert!(
        !resolve_turn_message_actions(TurnActionInput {
            turn_is_latest: false,
            ..base_in
        })
        .retry_uses_rewind,
        "P1-2: Retry on an older turn must NOT silently rewind later turns"
    );
    assert!(
        !resolve_turn_message_actions(TurnActionInput {
            turn_has_file_changes: false,
            ..base_in
        })
        .can_rewind_files,
        "CC6: read-only turn must NOT offer Restore files"
    );
    let closed_by_an_undo = TurnActionInput {
        session_is_hot: false,
        ..base_in
    };
    assert!(
        resolve_turn_message_actions(closed_by_an_undo).can_rewind_files,
        "a second undo offers Restore files although the first one closed the session"
    );
    assert!(
        !resolve_turn_message_actions(TurnActionInput {
            session_can_resume: false,
            ..closed_by_an_undo
        })
        .can_rewind_files,
        "a session that cannot be resumed cannot restore files"
    );
    let only_commands = resolve_turn_message_actions(TurnActionInput {
        turn_has_file_changes: false,
        turn_has_command_changes: true,
        ..base_in
    });
    assert!(!only_commands.can_rewind_files && only_commands.files_stay_changed);
    let cannot_restore = resolve_turn_message_actions(TurnActionInput {
        rewind: claude_no_preview,
        ..base_in
    });
    assert!(
        !cannot_restore.can_rewind_files && cannot_restore.files_stay_changed,
        "P3-1: file_preview=false must NOT offer Restore files, and says that files stay changed"
    );
    let inherited = resolve_turn_message_actions(TurnActionInput {
        turn_in_current_session: false,
        session_is_hot: false,
        ..base_in
    });
    assert!(
        inherited.can_fork
            && !inherited.can_rewind_conversation
            && inherited.rewind_disabled_reason.is_some()
            && !inherited.can_rewind_files,
        "P2-3: inherited turns remain forkable while resumable and explain why Rewind is disabled"
    );
    let missing_parent = resolve_turn_message_actions(TurnActionInput {
        turn_in_current_session: false,
        parent_chat_exists: false,
        ..base_in
    });
    assert!(
        !missing_parent.can_fork && missing_parent.fork_disabled_reason.is_some(),
        "P2-3: Fork must be disabled with a reason when the parent chat was deleted"
    );
    let cut_off = resolve_turn_message_actions(TurnActionInput {
        turn_state: TurnState::Cancelled,
        ..base_in
    });
    assert!(!cut_off.can_fork && cut_off.fork_disabled_reason.unwrap().contains("cut off"));
    let missing_harness = resolve_turn_message_actions(TurnActionInput {
        harness_available: false,
        ..base_in
    });
    assert!(
        !missing_harness.can_fork && missing_harness.fork_disabled_reason.is_some(),
        "P2-3: Fork must be disabled with a reason when the harness is uninstalled"
    );
    assert!(
        !resolve_turn_message_actions(TurnActionInput {
            turn_is_latest: false,
            turn_has_target: false,
            next_turn_has_target: true,
            ..base_in
        })
        .can_fork,
        "P3-16: mid-history fork must require the turn's own native target too"
    );
    assert_eq!(
        resolve_turn_message_actions(TurnActionInput {
            rewind: acp_cap,
            ..base_in
        }),
        TurnMessageActions {
            fork_disabled_reason: Some("This agent does not support forking conversations."),
            ..TurnMessageActions::default()
        },
        "H1 / S-034: unsupported ACP session shows disabled Fork with plain reason and hides Rewind"
    );

    // H1 + H3 GPUI test: Fork & Rewind controls respect capabilities; outdated harness prompt shows in composer.
    let base = std::env::temp_dir().join(format!("sage-h1-h3-gpui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let rt = BackendRuntime::open_in(base.join("profile")).expect("runtime");
    let proj_dir = base.join("repo");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let pid = rt.create_project(&proj_dir).unwrap().project.unwrap().id;
    let cid = rt.create_chat(&pid).unwrap();
    let mut page = rt.load_chat_page(&pid, &cid).unwrap();
    let sess_id = SageAgentSessionId::parse("sess-h1").unwrap();
    let tid = SageTurnId::parse("turn-h1-1").unwrap();
    let mut caps = sage_acp_protocol::intent::CapabilitySnapshotV1 {
        schema_version: sage_acp_protocol::contract::SchemaVersionV1,
        protocol_version: sage_acp_protocol::contract::RequiredText::new(
            "pv",
            "claude-sdk-2.1.326",
        )
        .unwrap(),
        new_session: true,
        resume_session: true,
        load_session: false,
        close_session: false,
        prompt: true,
        cancel: true,
        rewind: claude_326,
        native_session_compact: true,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: true,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: true,
        model_change_during_turn: true,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: true,
        prompt_images: true,
        config_count: 0,
    };
    let mk_sess =
        |c: sage_acp_protocol::intent::CapabilitySnapshotV1| sage_acp_store::SessionProjection {
            id: sess_id.clone(),
            ordinal: 1,
            binding_id: sage_acp_protocol::intent::BindingId::new("b", "claude-code-sdk").unwrap(),
            model_id: None,
            state: sage_acp_protocol::lifecycle::SessionState::Ready,
            residency: sage_acp_protocol::lifecycle::Residency::Hot,
            runtime_epoch: Some(RuntimeEpoch::new(1).unwrap()),
            next_runtime_epoch: None,
            capabilities: c,
            permission_requests: true,
            revision: EntityRevision::ZERO,
            projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
            legacy: false,
        };
    page.current_session_id = Some(sess_id.clone());
    page.sessions = BoundedVec::new("sessions", vec![mk_sess(caps.clone())]).unwrap();
    let turn_edit = ItemProjection {
        id: SageItemId::parse("i-edit1").unwrap(),
        project_id: page.project_id.clone(),
        chat_id: page.chat_id.clone(),
        session_id: sess_id.clone(),
        turn_id: tid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 2,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        tool_state: Some(sage_acp_protocol::lifecycle::ToolState::Completed),
        content: ItemContent::ToolCall {
            presentation: sage_acp_store::ToolPresentation::Edit {
                label: SafeText::new("l", "Edit src/lib.rs").unwrap(),
                resources: BoundedVec::default(),
                additions: Some(2),
                deletions: Some(1),
                preview_hunk: None,
            },
            input_summary: None,
            output_summary: None,
        },
        revision: EntityRevision::ZERO,
        created_at: 10_500,
        updated_at: 10_500,
        terminal_at: Some(10_500),
    };
    let turn = TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid.clone(),
        session_id: sess_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::ZERO,
        created_at: 10_000,
        updated_at: 12_000,
        terminal_at: Some(12_000),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new(
            "items",
            vec![
                ItemProjection {
                    id: SageItemId::parse("i-u1").unwrap(),
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sess_id.clone(),
                    turn_id: tid.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: 1,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    content: ItemContent::UserPrompt {
                        text: SafeText::new("p", "Hello").unwrap(),
                    },
                    revision: EntityRevision::ZERO,
                    created_at: 10_000,
                    updated_at: 10_000,
                    terminal_at: Some(10_000),
                },
                turn_edit,
                ItemProjection {
                    id: SageItemId::parse("i-a1").unwrap(),
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sess_id.clone(),
                    turn_id: tid.clone(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: 3,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    content: ItemContent::Text {
                        role: TextRole::Assistant,
                        text: SafeText::new("t", "Hi there").unwrap(),
                        phase: None,
                    },
                    revision: EntityRevision::ZERO,
                    created_at: 11_000,
                    updated_at: 12_000,
                    terminal_at: Some(12_000),
                },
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
    let old_codex = HarnessDefinition {
        id: "codex".into(),
        name: "Codex".into(),
        description: "Codex CLI".into(),
        install_state: "available".into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some("codex-app-server".into()),
        account_model_discovery: true,
        access_modes: Vec::new(),
        version: Some("0.146.0".into()),
        version_checking: false,
        bound_version: Some("0.146.0".into()),
        characterisation: Some(sage_domain::harness::HarnessCharacterisation::Uncharacterised),
        unavailable_reason: Some(HarnessUnavailableReason::VersionTooOld),
        sign_in: None,
        brand: Some(sage_domain::harness::HarnessBrand::Codex),
        update: None,
        latest_version: None,
        requires_project_root: true,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: Some("npm install -g @openai/codex@latest".into()),
        minimum_version: Some("0.167.0".into()),
        config_dir_env_var: None,
    };
    let claude = HarnessDefinition {
        id: "claude".into(),
        name: "Claude Code".into(),
        binding_id: Some("claude-code-sdk".into()),
        brand: Some(sage_domain::harness::HarnessBrand::Claude),
        ..old_codex.clone()
    };
    let prompt = outdated_harness_prompt_for(&old_codex).expect("H3 prompt");
    assert_eq!(
        prompt.headline,
        "Codex 0.146.0 is older than Sage needs (0.167.0)"
    );
    assert_eq!(
        prompt.update_command.as_deref(),
        Some("npm install -g @openai/codex@latest")
    );

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.harnesses = vec![old_codex];
        s.selected_harness_id = Some("codex".into());
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(gpui::px(1280.0), gpui::px(900.0)));
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    // H1: Claude 2.1.326 hot session shows Fork on user & assistant and Rewind on user (with file-restore choice).
    assert!(
        vcx.debug_bounds("fork-u-primary-turn-h1-1").is_some(),
        "H1 user fork button"
    );
    assert!(
        vcx.debug_bounds("fork-a-primary-turn-h1-1").is_some(),
        "H1 assistant fork button"
    );
    let rw_btn = vcx
        .debug_bounds("rewind-u-primary-turn-h1-1")
        .expect("H1 user rewind button");
    vcx.simulate_click(rw_btn.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("rewind-choice-conv-primary-turn-h1-1")
            .is_some()
            && vcx
                .debug_bounds("rewind-choice-files-primary-turn-h1-1")
                .is_some(),
        "H1/CC6: clicking rewind on a file-editing turn offers conversation-only and restore-files"
    );
    // P3-2: pressing Escape closes the rewind choice overlay.
    vcx.update(|_, cx| sage_gpui::shell::register_keybindings(cx));
    vcx.simulate_keystrokes("escape");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("rewind-choice-conv-primary-turn-h1-1")
            .is_none(),
        "P3-2: Escape must dismiss the rewind choice menu"
    );
    // CC3 + CC4: persisted per-chat access mode and active chat id survive bootstrap reload.
    let rt_check = state.read_with(vcx, |s, _| s.runtime.clone());
    let cid2 = rt_check.create_chat(&pid).unwrap();
    let _ = rt_check.settings().set_chat_access(
        sess_id.as_str(),
        sage_acp_protocol::access_mode::SessionAccessMode::Plan,
        100,
    );
    rt_check.persist_active_chat_id(&pid, &cid2);
    let snap = rt_check.bootstrap().expect("bootstrap snapshot");
    assert_eq!(
        snap.active_tab_id.as_deref(),
        Some(cid2.as_str()),
        "CC4: persisted active chat id must survive restart in bootstrap snapshot"
    );
    assert_eq!(
        rt_check.settings().chat_access(sess_id.as_str()).unwrap(),
        Some(sage_acp_protocol::access_mode::SessionAccessMode::Plan),
        "CC3: persisted per-chat access mode must reload across restart"
    );
    // H3: outdated harness banner renders above composer with Copy / Re-check / Settings.
    assert!(
        vcx.debug_bounds("outdated-harness-banner-primary-codex")
            .is_some(),
        "H3 banner"
    );
    let copy_b = vcx
        .debug_bounds("outdated-harness-copy-primary-codex")
        .expect("H3 Copy");
    assert!(
        vcx.debug_bounds("outdated-harness-recheck-primary-codex")
            .is_some(),
        "H3 Re-check"
    );
    let settings_b = vcx
        .debug_bounds("outdated-harness-settings-primary-codex")
        .expect("H3 Settings");
    vcx.simulate_click(copy_b.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(state.read_with(vcx, |s, _| {
        s.toasts
            .iter()
            .any(|t| t.message == "Copied update command")
    }));
    vcx.simulate_click(settings_b.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(
        state.read_with(vcx, |s, _| s.requested_settings_section),
        Some(sage_gpui::state::SettingsSection::Harnesses),
        "H3: clicking Settings link in outdated-harness prompt must open Harnesses settings"
    );
    state.update(vcx, |s, cx| {
        s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));

    // H1 / S-034 negative case: switching session capability to Antigravity/ACP renders disabled
    // Fork controls (with plain-language reason tooltip; clicks are no-ops) and hides Rewind.
    caps.rewind = acp_cap;
    state.update(vcx, |s, cx| {
        if let Some(loaded) = s.chat_pages.get_mut(&cid) {
            loaded.page.sessions = BoundedVec::new("sessions", vec![mk_sess(caps)]).unwrap();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        }
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("fork-u-primary-turn-h1-1").is_some()
            && vcx.debug_bounds("fork-a-primary-turn-h1-1").is_some()
            && vcx.debug_bounds("rewind-u-primary-turn-h1-1").is_none(),
        "H1 / S-034: unsupported ACP session must show disabled Fork controls and hide Rewind"
    );
    assert!(
        vcx.debug_bounds("reply-author-Codex").is_none(),
        "an agent that is no longer in Sage must not hand its replies to the chosen one"
    );
    state.update(vcx, |s, cx| {
        s.harnesses.push(claude);
        cx.notify();
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let author = vcx
        .debug_bounds("reply-author-Claude Code")
        .expect("the reply names the agent that wrote it, not the one chosen for the next message");
    let answer = vcx.debug_bounds("fork-a-primary-turn-h1-1").unwrap();
    assert!(author.bottom() <= answer.top());
    let pages_before = state.read_with(vcx, |s, _| s.chat_pages.len());
    let active_before = state.read_with(vcx, |s, _| s.active_chat_id.clone());
    let disabled_fork = vcx
        .debug_bounds("fork-a-primary-turn-h1-1")
        .expect("disabled Fork button mounted");
    vcx.simulate_click(disabled_fork.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        state.read_with(vcx, |s, _| (s.chat_pages.len(), s.active_chat_id.clone())),
        (pages_before, active_before),
        "S-034: clicking disabled Fork button must not create or switch to a forked chat"
    );
    let _ = std::fs::remove_dir_all(&base);
}

struct FakeCodex {
    base: std::path::PathBuf,
    codex_bin: std::path::PathBuf,
}

impl FakeCodex {
    fn install() -> Self {
        let base = std::env::temp_dir().join(format!("sage-fake-codex-{}", uuid::Uuid::new_v4()));
        let profile = base.join("profile");
        let repo = base.join("repo");
        let bin_dir = base.join("bin");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let pkg_dir = bin_dir.join("node_modules/@openai/codex");
        std::fs::create_dir_all(pkg_dir.join("bin")).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            br#"{"name":"@openai/codex","version":"0.120.0","bin":{"codex":"bin/codex.js"}}"#,
        )
        .unwrap();
        let mode_file = base.join("mode.txt");
        let seq_file = base.join("seq.txt");
        std::fs::write(&mode_file, "ok").unwrap();
        std::fs::write(&seq_file, "0").unwrap();
        let script = pkg_dir.join("bin/codex.js");
        let ver = sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
        let root_js = serde_json::to_string(base.to_str().unwrap()).unwrap();
        std::fs::write(
        &script,
        format!(
            r#"const fs = require('node:fs');
const readline = require('node:readline');
const {{ spawn }} = require('node:child_process');
const path = require('node:path');
if (process.argv.includes('--version')) {{
  process.stdout.write('codex-cli {ver}\n');
  process.exit(0);
}}
const root = {root_js};
const logPath = path.join(root, 'rpc.jsonl');
const modePath = path.join(root, 'mode.txt');
const seqPath = path.join(root, 'seq.txt');
const writerPath = (thread) => path.join(root, `${{thread}}.writer`);
const heldElsewhere = (thread) => {{
  if (!fs.existsSync(writerPath(thread))) return false;
  const writer = fs.readFileSync(writerPath(thread), 'utf8');
  if (writer === 'archived') return true;
  try {{ return Number(writer) !== process.pid && process.kill(Number(writer), 0); }} catch {{ return false; }}
}};
const runs = () => fs.readFileSync(modePath, 'utf8').trim() === 'own_model' ? 'gpt-own' : 'gpt-5.4';
const nextSeq = () => {{
  const n = Number(fs.readFileSync(seqPath, 'utf8').trim() || '0') + 1;
  fs.writeFileSync(seqPath, String(n));
  return n;
}};
const send = (obj) => process.stdout.write(JSON.stringify(obj) + '\n');
setInterval(() => {{
  if (fs.readFileSync(modePath, 'utf8').trim() === 'stopped') process.exit(1);
}}, 20).unref();
const rl = readline.createInterface({{ input: process.stdin, crlfDelay: Infinity }});
rl.on('line', (line) => {{
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  const mode = fs.readFileSync(modePath, 'utf8').trim();
  fs.appendFileSync(logPath, JSON.stringify({{ method: msg.method, params: msg.params, result: msg.result }}) + '\n');
  if (msg.id === undefined || !msg.method) return;
  if (mode === 'silent') {{
    spawn(process.execPath, ['-e', 'setTimeout(() => {{}}, 20000)'], {{ detached: true, stdio: ['ignore', 'inherit', 'inherit'] }}).unref();
    return;
  }}
  if (msg.method === 'initialize') {{
    send({{ id: msg.id, result: {{ userAgent: 'sage/{ver}', codexHome: process.env.CODEX_HOME || root, platformFamily: process.platform === 'win32' ? 'windows' : 'unix', platformOs: process.platform === 'win32' ? 'windows' : process.platform }} }});
  }} else if (msg.method === 'account/read') {{
    send({{ id: msg.id, result: {{ account: {{ type: 'chatgpt', email: 'test@example.com', planType: 'plus' }}, requiresOpenaiAuth: false }} }});
  }} else if (msg.method === 'model/list') {{
    const models = {{ id: msg.id, result: {{ data: [{{ id: 'gpt-5.4', model: 'gpt-5.4', displayName: 'GPT-5.4', isDefault: true, defaultReasoningEffort: mode === 'no_levels' ? 'unlisted' : 'medium', supportedReasoningEfforts: [{{ reasoningEffort: 'medium', description: 'Medium' }}, {{ reasoningEffort: 'high', description: 'High' }}] }}, ...(mode === 'own_model' || mode === 'two_models' ? [{{ id: 'gpt-own', model: 'gpt-own', displayName: 'Own', supportedReasoningEfforts: [] }}] : [])], nextCursor: null }} }};
    if (mode !== 'silent_models') send(models);
  }} else if (msg.method === 'thread/goal/get') {{
    send({{ id: msg.id, result: {{ goal: null }} }});
  }} else if (msg.method === 'thread/start') {{
    send({{ id: msg.id, result: {{ thread: {{ id: mode === 'gone' ? 'thr-new' : 'thr-parent' }}, model: runs() }} }});
  }} else if (msg.method === 'thread/fork') {{
    const n = nextSeq();
    fs.writeFileSync(writerPath(`thr-fork-${{n}}`), String(process.pid));
    send({{ id: msg.id, result: {{ thread: {{ id: `thr-fork-${{n}}`, forkedFromId: msg.params?.threadId ?? 'thr-parent' }}, model: 'gpt-5.4' }} }});
  }} else if (msg.method === 'thread/archive') {{
    fs.writeFileSync(writerPath(msg.params.threadId), 'archived');
    send({{ id: msg.id, result: {{}} }});
  }} else if (msg.method === 'thread/unarchive') {{
    fs.rmSync(writerPath(msg.params.threadId));
    send({{ id: msg.id, result: {{ thread: {{ id: msg.params.threadId }} }} }});
  }} else if (msg.method === 'thread/resume') {{
    const tid = msg.params?.threadId ?? '';
    if (heldElsewhere(tid)) {{
      send({{ id: msg.id, error: {{ code: -32600, message: `thread ${{tid}} already has an active writer` }} }});
    }} else if (mode === 'not_found' && tid === 'thr-fork-2') {{
      send({{ id: msg.id, error: {{ code: -32600, message: 'no rollout found for thread' }} }});
    }} else if (mode === 'damaged') {{
      send({{ id: msg.id, error: {{ code: -32603, message: 'failed to read the thread history' }} }});
    }} else if (mode === 'stops_while_loading') {{
      process.exit(1);
    }} else if (mode === 'gone') {{
      send({{ id: msg.id, error: {{ code: -32600, message: 'no rollout found for thread' }} }});
    }} else if (mode === 'signed_out' && tid.startsWith('thr-fork-')) {{
      send({{ id: msg.id, error: {{ code: -32000, message: 'authentication required: sign-in required' }} }});
    }} else {{
      const reply = {{ id: msg.id, result: {{ thread: {{ id: tid }}, model: runs(), reasoningEffort: null }} }};
      setTimeout(() => send(reply), mode === 'slow_resume' ? 700 : 0);
    }}
  }} else if (msg.method === 'turn/start') {{
    const n = nextSeq();
    const tid = msg.params?.threadId ?? 'thr-parent';
    const turnId = `turn-${{n}}`;
    const started = () => {{
      send({{ id: msg.id, result: {{ turn: {{ id: turnId }} }} }});
      send({{ method: 'turn/started', params: {{ threadId: tid, turn: {{ id: turnId, status: 'inProgress' }} }} }});
    }};
    if (mode === 'slow_start') return setTimeout(started, 700);
    started();
    if (mode.startsWith('busy')) {{
      if (mode === 'busy_command') spawn(process.execPath, ['-e', `setInterval(() => fs.writeFileSync(process.argv[1], ''), 20)`, path.join(root, 'command_runs')], {{ stdio: 'ignore' }});
      send({{ method: 'item/agentMessage/delta', params: {{ threadId: tid, turnId, itemId: `msg-${{n}}`, delta: 'half an answer' }} }});
      return;
    }}
    const command = {{ id: 'ping', type: 'commandExecution', command: 'ping', status: 'inProgress', processId: '7' }};
    if (mode === 'asks') {{
      const asked = {{ threadId: tid, turnId, itemId: 'ls' }};
      send({{ method: 'item/started', params: {{ threadId: tid, turnId, item: {{ id: 'ls', type: 'commandExecution', command: 'ls', status: 'inProgress' }} }} }});
      send({{ id: 900, method: 'item/commandExecution/requestApproval', params: {{ ...asked, command: 'ls', cwd: process.cwd() }} }});
      return;
    }}
    if (mode === 'asks_while_working') {{
      const questions = [{{ title: 'Which database?', options: ['Postgres', 'SQLite'] }}];
      const item = {{ id: 'ask', type: 'agentMessage', text: 'Which database?', phase: 'final_answer', delivery: 'async', questions }};
      for (const method of ['item/started', 'item/completed']) send({{ method, params: {{ threadId: tid, turnId, item }} }});
      return;
    }}
    if (mode.startsWith('asks_')) {{
      const question = {{ id: 'db', header: 'Database', question: 'Which one?', isOther: true, isSecret: mode === 'asks_secret', options: mode === 'asks_choice' ? [{{ label: 'mysql', description: '' }}, {{ label: 'sqlite', description: '' }}] : null }};
      send({{ id: 901, method: 'item/tool/requestUserInput', params: {{ threadId: tid, turnId, itemId: 'ask', questions: mode === 'asks_two' ? [question, {{ ...question, id: 'region' }}] : [question] }} }});
      return;
    }}
    if (mode === 'background') send({{ method: 'item/started', params: {{ threadId: tid, turnId, item: command }} }});
    const plans = msg.params.collaborationMode?.mode === 'plan';
    const item = plans ? {{ type: 'plan', text: '# Add a file\n\n1. Create `a.txt`' }} : {{ type: 'agentMessage', text: 'ok' }};
    send({{ method: 'item/completed', params: {{ threadId: tid, turnId, item: {{ id: `msg-${{n}}`, ...item }} }} }});
    send({{ method: 'turn/completed', params: {{ threadId: tid, turn: {{ id: turnId, status: 'completed' }} }} }});
    if (mode.startsWith('output_of_')) {{
      const from = {{ threadId: tid, turnId: mode.slice('output_of_'.length) }};
      send({{ method: 'item/commandExecution/outputDelta', params: {{ ...from, itemId: 'ping', delta: 'reply' }} }});
      send({{ method: 'item/completed', params: {{ ...from, item: {{ ...command, status: 'completed', exitCode: 0 }} }} }});
    }}
  }} else if (msg.method === 'turn/interrupt' && mode !== 'ignores_stop') {{
    send({{ id: msg.id, result: {{}} }});
    send({{ method: 'turn/completed', params: {{ threadId: msg.params.threadId, turn: {{ id: msg.params.turnId, status: mode === 'finishes' ? 'completed' : 'interrupted' }} }} }});
  }} else if (msg.method === 'turn/steer') {{
    send({{ id: msg.id, result: {{ turnId: msg.params.expectedTurnId }} }});
  }} else {{
    send({{ id: msg.id, result: {{}} }});
  }}
}});
"#
        ),
    )
    .unwrap();
        #[cfg(windows)]
        let codex_bin = {
            let p = bin_dir.join("codex.cmd");
            std::fs::write(
                &p,
                "@echo off\r\nnode \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
            )
            .unwrap();
            p
        };
        #[cfg(not(windows))]
        let codex_bin = {
            use std::os::unix::fs::PermissionsExt;
            let p = bin_dir.join("codex");
            std::fs::write(
            &p,
            "#!/bin/sh\nexec node \"$(dirname \"$0\")/node_modules/@openai/codex/bin/codex.js\" \"$@\"\n",
        )
        .unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o700);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        };

        let codex_home = base.join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::write(
            codex_home.join("config.toml"),
            "[windows]\nsandbox = \"unelevated\"\n",
        )
        .unwrap();
        Self { base, codex_bin }
    }

    fn mode_file(&self) -> std::path::PathBuf {
        self.base.join("mode.txt")
    }

    fn rpc_log(&self) -> String {
        std::fs::read_to_string(self.base.join("rpc.jsonl")).unwrap_or_default()
    }

    fn open_runtime(&self) -> BackendRuntime {
        self.open_runtime_in("profile")
    }

    fn open_runtime_in(&self, profile: &str) -> BackendRuntime {
        let mut last_err = None;
        let mut opened = None;
        for _ in 0..20 {
            match BackendRuntime::open_in(self.base.join(profile)) {
                Ok(rt) => {
                    opened = Some(rt);
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        let rt = opened.unwrap_or_else(|| panic!("open runtime: {:?}", last_err));
        let mut rx = rt.subscribe();
        let wait_init = Instant::now() + Duration::from_secs(5);
        while Instant::now() < wait_init {
            if matches!(
                rx.try_recv(),
                Ok(BackendEvent::HarnessRefreshFinished { .. })
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        rt.settings()
            .set_harness_override(
                "codex",
                Some(self.codex_bin.to_str().unwrap()),
                Some(self.base.join("codex-home").to_str().unwrap()),
            )
            .expect("override codex binary");
        rt.rediscover_harnesses_blocking();
        rt
    }

    fn chat_with_one_turn(&self, rt: &BackendRuntime) -> (String, String) {
        self.chat_with_one_turn_in(rt, "repo")
    }

    fn chat_with_one_turn_in(&self, rt: &BackendRuntime, repo: &str) -> (String, String) {
        let repo = self.base.join(repo);
        std::fs::create_dir_all(&repo).unwrap();
        let project = rt.create_project(&repo).unwrap().project.unwrap().id;
        let chat = rt.create_chat(&project).unwrap();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "first"),
            Box::new(|| ()),
        );
        self.wait_turn_complete(rt, &project, &chat, 1);
        (project, chat)
    }

    fn chat_that_is_asked(&self, rt: &BackendRuntime, mode: &str) -> (String, String) {
        let (project, chat) = self.chat_with_one_turn(rt);
        std::fs::write(self.mode_file(), mode).unwrap();
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "list the files");
        prompt.access_mode = M::Ask;
        rt.send_prompt_async(prompt, Box::new(|| ()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.open_requests().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "asks: {}", self.rpc_log());
            std::thread::sleep(Duration::from_millis(20));
        }
        (project, chat)
    }

    fn wait_half_an_answer(
        &self,
        rt: &BackendRuntime,
        project: &str,
        chat: &str,
    ) -> sage_acp_store::AcpChatPage {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let page = rt.load_chat_page(project, chat).unwrap();
            let turn = &page.turns.as_slice()[0];
            if !turn.state.is_terminal() && turn.items.as_slice().len() == 2 {
                return page;
            }
            assert!(Instant::now() < deadline, "{}", self.rpc_log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop_agent(&self, rt: &BackendRuntime, project: &str, chat: &str) {
        std::fs::write(self.mode_file(), "stopped").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while current_session(rt, project, chat).residency
            != sage_acp_protocol::lifecycle::Residency::Cold
        {
            assert!(Instant::now() < deadline, "the stopped agent was released");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn start_unfinished_turn(&self, rt: &BackendRuntime, project: &str, chat: &str) {
        std::fs::write(self.mode_file(), "busy").unwrap();
        rt.send_prompt_async(
            codex_prompt(project, chat, Some("high"), "interrupted"),
            Box::new(|| ()),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while current_session(rt, project, chat).state
            != sage_acp_protocol::lifecycle::SessionState::Active
            || self.count_rpc("turn/start") < 2
        {
            assert!(Instant::now() < deadline, "the second turn started");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn send_during_the_turn(&self, rt: &BackendRuntime, project: &str, chat: &str, text: &str) {
        let items = || {
            let page = rt.load_chat_page(project, chat).unwrap();
            page.turns.as_slice()[0].clone()
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while items().items.as_slice().len() < 2 {
            assert!(Instant::now() < deadline, "the answer started");
            std::thread::sleep(Duration::from_millis(20));
        }
        let turn = items();
        rt.steer_turn_async(
            sage_gpui::runtime::SteerTurnRequest {
                project_id: project.into(),
                chat_id: chat.into(),
                session_id: turn.session_id.as_str().into(),
                turn_id: turn.id.as_str().into(),
                binding_id: "codex-app-server".into(),
                queue_id: 1,
                prompt_text: text.into(),
                images: Vec::new(),
                plans_under: None,
            },
            Box::new(|| ()),
        );
        while items().items.as_slice().len() < 3 {
            assert!(Instant::now() < deadline, "the message was accepted");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn sent_turns(&self) -> Vec<serde_json::Value> {
        self.rpc_log()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|rpc| rpc["method"] == "turn/start")
            .map(|rpc| rpc["params"].clone())
            .collect()
    }

    fn wait_turn_complete(
        &self,
        rt: &BackendRuntime,
        pid: &str,
        cid: &str,
        want_turns: usize,
    ) -> sage_acp_store::AcpChatPage {
        let mut rx = rt.subscribe();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            while let Ok(ev) = rx.try_recv() {
                if let BackendEvent::SendFailed { chat_id, error, .. } = ev
                    && chat_id == cid
                {
                    panic!("SendFailed on {cid}: {error}; rpc={}", self.rpc_log());
                }
            }
            if let Ok(page) = rt.load_chat_page(pid, cid) {
                let done = page
                    .turns
                    .as_slice()
                    .iter()
                    .filter(|t| t.state == sage_acp_protocol::lifecycle::TurnState::Completed)
                    .count();
                if done >= want_turns {
                    return page;
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        panic!(
            "timed out waiting for {want_turns} completed turns on {cid}; rpc={}",
            self.rpc_log()
        );
    }

    fn count_rpc(&self, method: &str) -> usize {
        self.rpc_log()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v.get("method").and_then(|m| m.as_str()) == Some(method))
            .count()
    }
}

fn current_session(
    rt: &BackendRuntime,
    project: &str,
    chat: &str,
) -> sage_acp_store::SessionProjection {
    let page = rt.load_chat_page(project, chat).unwrap();
    page.sessions
        .as_slice()
        .iter()
        .find(|session| Some(&session.id) == page.current_session_id.as_ref())
        .unwrap()
        .clone()
}

struct ShutdownRuntime(BackendRuntime);
impl Drop for ShutdownRuntime {
    fn drop(&mut self) {
        self.0.shutdown_background_workers();
    }
}

fn codex_prompt(
    project_id: &str,
    chat_id: &str,
    effort: Option<&str>,
    text: &str,
) -> SendPromptRequest {
    SendPromptRequest {
        project_id: project_id.into(),
        chat_id: chat_id.into(),
        binding_id: "codex-app-server".into(),
        model_id: Some("gpt-5.4".into()),
        effort: effort.map(Into::into),
        access_mode: M::WorkspaceWrite,
        prompt_text: text.into(),
        images: Vec::new(),
    }
}

#[gpui::test]
fn a_chat_started_without_a_model_shows_and_keeps_the_one_the_agent_runs(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    std::fs::write(codex.mode_file(), "own_model").unwrap();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let repo = rt.create_project(&codex.base.join("repo")).unwrap();
        let project = repo.project.unwrap().id;
        let chat = rt.create_chat(&project).unwrap();
        (project, chat)
    };
    let mut shown = Vec::new();
    for turns in 1..=2 {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        rt.switch_project(&project).unwrap();
        let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(rt.clone()));
        let mut show = |cx: &mut TestAppContext| {
            state.update(cx, |s, cx| {
                s.select_chat(chat.clone(), cx);
                s.reload_chat_page(&project, &chat, cx);
            });
            cx.run_until_parked();
            let sel = state.read_with(cx, |s, _| s.selection_for_chat(&chat));
            shown.push(sel.model_id.clone());
            sel
        };
        if turns == 1 {
            state.update(cx, |s, _| {
                s.chat_selections.insert(
                    chat.clone(),
                    sage_gpui::state::ChatComposerSelection {
                        harness_id: Some("codex".into()),
                        ..Default::default()
                    },
                )
            });
        }
        let before = show(cx);
        let request = SendPromptRequest {
            model_id: before.model_id,
            ..codex_prompt(&project, &chat, None, "hello")
        };
        rt.send_prompt_async(request, Box::new(|| ()));
        codex.wait_turn_complete(&rt, &project, &chat, turns);
        show(cx);
        let side = rt.create_chat(&project).unwrap();
        let without_levels = SendPromptRequest {
            model_id: Some("gpt-own".into()),
            ..codex_prompt(&project, &side, Some("off"), "aside")
        };
        rt.send_prompt_async(without_levels, Box::new(|| ()));
        codex.wait_turn_complete(&rt, &project, &side, 1);
    }
    let own = Some("gpt-own".to_owned());
    assert_eq!(shown, [None, own.clone(), own.clone(), own]);
    let _ = std::fs::remove_dir_all(&codex.base);
}

fn another_agent_answers(rt: &BackendRuntime, project: &str, chat: &str) -> String {
    let page = rt.load_chat_page(project, chat).unwrap();
    let digest = "a".repeat(64);
    let other = sage_acp_store::replace_session_head(
        rt.database(),
        sage_acp_store::ReplaceSessionHeadCommand {
            start: sage_acp_store::StartSessionCommand {
                project_id: page.project_id.clone(),
                chat_id: page.chat_id.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                binding_id: sage_acp_protocol::intent::BindingId::new("bindingId", "claude-sdk")
                    .unwrap(),
                binding_digest: digest.clone(),
                harness_version: None,
                model_id: None,
                now_millis: 100,
            },
            carry_context: true,
        },
    )
    .unwrap()
    .session_id;
    let other = other.as_str().to_owned();
    let connection = rt.database().write_connection().unwrap();
    connection
        .execute_batch(&format!(
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind)
               VALUES('{project}','{chat}','{other}',1,'exited','{digest}',100,100,'expected');
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
               VALUES('turn-other','{project}','{chat}','{other}',1,0,'intent-other','completed','correlated',1,100,100,100);"
        ))
        .unwrap();
    other
}

#[test]
fn an_agent_picked_again_remembers_the_chat_and_gets_what_it_missed() {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        codex.chat_with_one_turn(&rt)
    };
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let other = another_agent_answers(&rt, &project, &chat);
    let connection = rt.database().write_connection().unwrap();
    let question = sage_gpui::state::compose_prompt(
        "When does the harbour open?",
        &[sage_gpui::state::ComposerAttachment {
            id: String::new(),
            label: ".env".into(),
            kind: "secret".into(),
            content: "TOKEN=hunter2".into(),
            byte_len: 13,
            image_media_type: None,
            image_bytes: None,
            image_preview: None,
        }],
        &[],
    );
    for (at, payload) in [
        serde_json::json!({"kind":"text","payload":{"role":"user","text":question}}).to_string(),
        serde_json::json!({"kind":"text","payload":{"text":"[Attachment: old.env (file)]\nTOKEN=hunter2"}})
            .to_string(),
        serde_json::json!({"kind":"text","payload":{"text":"At nine."}}).to_string(),
    ]
    .iter()
    .enumerate()
    {
        connection
            .execute_batch(&format!(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                   VALUES('item-other-{at}','{project}','{chat}','{other}','turn-other',1,{at},'primary','text','completed','{payload}',{},'{}',0,100,100,100);",
                payload.len(),
                sage_acp_store::hex_digest(payload.as_bytes())
            ))
            .unwrap();
    }
    drop(connection);

    for (text, turns) in [("undone", 3), ("second", 3), ("third", 4)] {
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), text),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, turns);
        assert!(page.session_notices.is_empty());
        if text == "undone" {
            let turn = page.turns.as_slice().first().unwrap();
            sage_acp_store::record_turn_undone(
                rt.database(),
                &sage_acp_store::TurnUndoneCommand {
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: turn.session_id.clone(),
                    runtime_epoch: turn.runtime_epoch,
                    turn_id: turn.id.clone(),
                    rewind_turns: Vec::new(),
                    harness_reverted: true,
                    cut_at: None,
                    now_millis: 200,
                },
            )
            .unwrap();
        }
    }
    assert_eq!(codex.count_rpc("thread/start"), 1);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
    let told: Vec<bool> = codex
        .sent_turns()
        .iter()
        .map(|turn| {
            turn.to_string()
                .contains("User: When does the harbour open?\\n[Attachment: .env]\\n\\nAssistant: [Attachment: old.env (file)]\\n[…]\\n\\nAssistant: At nine.")
        })
        .collect();
    assert_eq!(told, [false, true, true, false]);
    assert!(!codex.rpc_log().contains("hunter2"));
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_message_after_a_request_the_agent_never_answered_continues_the_same_conversation() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let page = rt.load_chat_page(&project, &chat).unwrap();

    std::fs::write(codex.mode_file(), "silent").unwrap();
    let turn = page.turns.as_slice()[0].id.as_str();
    assert!(rt.fork_chat_from_turn(&project, &chat, turn).is_err());
    std::fs::write(codex.mode_file(), "ok").unwrap();

    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "second"),
        Box::new(|| ()),
    );
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.count_rpc("thread/start"), 1);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_ninth_project_starts_codex_while_eight_others_keep_it_open() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    for project in 0..=sage_core::limits::LIMITS.process.operational_live_trees {
        codex.chat_with_one_turn_in(&rt, &format!("repo-{project}"));
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_background_command_that_reports_after_later_answers_keeps_the_agent() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    std::fs::write(codex.mode_file(), "background").unwrap();
    let (project, chat) = codex.chat_with_one_turn(&rt);

    std::fs::write(codex.mode_file(), "output_of_turn-1").unwrap();
    for (text, answers) in [("second", 2), ("third", 3)] {
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), text),
            Box::new(|| ()),
        );
        codex.wait_turn_complete(&rt, &project, &chat, answers);
        std::thread::sleep(Duration::from_millis(300));
    }
    let page = rt.load_chat_page(&project, &chat).unwrap();
    assert!(page.session_notices.is_empty());
    std::fs::write(codex.mode_file(), "output_of_nothing").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "fourth"),
        Box::new(|| ()),
    );
    codex.wait_turn_complete(&rt, &project, &chat, 4);
    assert_eq!(
        codex.count_rpc("thread/resume"),
        0,
        "one agent answered all"
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let notices = loop {
        let page = rt.load_chat_page(&project, &chat).unwrap();
        if !page.session_notices.is_empty() {
            break page.session_notices;
        }
        assert!(Instant::now() < deadline, "the chat says its agent ended");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(notices[0].text.as_str().contains("Sage ended the agent"));
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_message_after_the_agent_stopped_in_the_middle_of_a_turn_continues_the_same_conversation() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);

    codex.start_unfinished_turn(&rt, &project, &chat);
    codex.stop_agent(&rt, &project, &chat);
    std::fs::write(codex.mode_file(), "ok").unwrap();

    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "second"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.count_rpc("thread/start"), 1);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
    assert!(page.session_notices.is_empty());
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_send_keeps_the_newer_access_choice_and_says_when_a_thinking_level_did_not_apply() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let project = rt.create_project(&codex.base.join("repo")).unwrap();
    let project = project.project.unwrap().id;
    let chat = rt.create_chat(&project).unwrap();
    let send = |mode, effort| {
        let request = SendPromptRequest {
            access_mode: mode,
            ..codex_prompt(&project, &chat, effort, "hello")
        };
        rt.send_prompt_async(request, Box::new(|| ()));
    };
    send(M::FullAccess, None);
    rt.set_chat_access_mode(&project, &chat, Some("codex-app-server"), M::ReadOnly)
        .unwrap();
    codex.wait_turn_complete(&rt, &project, &chat, 1);
    codex.stop_agent(&rt, &project, &chat);
    std::fs::write(codex.mode_file(), "no_levels").unwrap();

    send(M::WorkspaceWrite, Some("high"));
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    let session = page.current_session_id.as_ref().unwrap();
    let saved = rt.settings().chat_access(session.as_str()).unwrap();
    assert_eq!(saved, Some(M::ReadOnly));
    let [notice] = page.session_notices.as_slice() else {
        panic!("one notice");
    };
    assert!(notice.text.as_str().contains("reported no thinking levels"));

    let follow_up = || {
        rt.resolve_delegated_access_mode(&project, &chat, "codex-app-server", None)
            .unwrap()
    };
    rt.set_chat_access_mode(&project, &chat, Some("codex-app-server"), M::FullAccess)
        .unwrap();
    assert_eq!(follow_up(), M::FullAccess);
    codex.stop_agent(&rt, &project, &chat);
    std::fs::write(codex.mode_file(), "ok").unwrap();
    send(M::ReadOnly, Some("high"));
    codex.wait_turn_complete(&rt, &project, &chat, 3);
    assert_eq!(codex.sent_turns()[2]["effort"], "high");
    assert_eq!(follow_up(), M::ReadOnly);

    let settings =
        sage_workbench_store::SettingsStore::open(&codex.base.join("earlier.db")).unwrap();
    let saved = || settings.chat_access(session.as_str()).unwrap();
    let draft = || settings.chat_draft_access("draft").unwrap().unwrap().mode;
    settings
        .set_chat_access(session.as_str(), M::Auto, 1)
        .unwrap();
    settings
        .set_chat_draft_access("draft", "codex-app-server", M::Ask, 1)
        .unwrap();
    settings
        .keep_saved_codex_chats_read_only(rt.database(), 2)
        .unwrap();
    assert_eq!((saved(), draft()), (Some(M::ReadOnly), M::ReadOnly));
    settings
        .set_chat_access(session.as_str(), M::Auto, 3)
        .unwrap();
    settings
        .keep_saved_codex_chats_read_only(rt.database(), 4)
        .unwrap();
    assert_eq!(saved(), Some(M::Auto));
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_chat_whose_agent_failed_before_an_update_continues_the_same_conversation() {
    for gone in [false, true] {
        let codex = FakeCodex::install();
        let (project, chat) = {
            let rt = codex.open_runtime();
            let _shutdown = ShutdownRuntime(rt.clone());
            codex.chat_with_one_turn(&rt)
        };
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        rt.database()
            .write_connection()
            .unwrap()
            .execute_batch(
                "DELETE FROM chat_session_heads;
                 UPDATE agent_sessions SET state='failed',terminal_at=updated_at;",
            )
            .unwrap();
        if gone {
            std::fs::write(codex.mode_file(), "gone").unwrap();
        }
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "second"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/resume"), 1);
        assert_eq!(codex.count_rpc("thread/start"), 1 + usize::from(gone));
        assert_eq!(page.session_notices.len(), usize::from(gone));
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn a_chat_the_agent_no_longer_has_continues_in_a_new_conversation_and_says_so() {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        codex.chat_with_one_turn(&rt)
    };
    std::fs::write(codex.mode_file(), "gone").unwrap();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());

    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "second"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
    assert_eq!(codex.count_rpc("thread/start"), 2);
    let notices: Vec<_> = page
        .session_notices
        .iter()
        .map(|notice| notice.text.as_str())
        .collect();
    assert_eq!(
        notices,
        [
            "Codex started a new conversation in this chat and does not remember the messages before it."
        ]
    );

    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "third"),
        Box::new(|| ()),
    );
    codex.wait_turn_complete(&rt, &project, &chat, 3);
    assert_eq!(codex.count_rpc("thread/start"), 2);
    rt.shutdown_background_workers();

    std::fs::write(codex.mode_file(), "").unwrap();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    another_agent_answers(&rt, &project, &chat);
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "fourth"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 5);
    assert_eq!(codex.count_rpc("thread/start"), 2);
    assert!(
        page.session_notices.is_empty(),
        "it was given what it missed"
    );
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_message_after_sage_ended_in_the_middle_of_a_turn_continues_the_same_conversation() {
    for crashed in [false, true] {
        let codex = FakeCodex::install();
        let left_by_a_crash = codex.base.join("crashed");
        std::fs::create_dir(&left_by_a_crash).unwrap();
        let (project, chat) = {
            let rt = codex.open_runtime();
            let _shutdown = ShutdownRuntime(rt.clone());
            let (project, chat) = codex.chat_with_one_turn(&rt);
            codex.start_unfinished_turn(&rt, &project, &chat);
            codex.send_during_the_turn(&rt, &project, &chat, "also this");
            if crashed {
                rt.database()
                    .connection()
                    .execute(
                        "VACUUM INTO ?1",
                        [left_by_a_crash.join("sage.db").to_string_lossy().as_ref()],
                    )
                    .unwrap();
            }
            (project, chat)
        };
        std::fs::write(codex.mode_file(), "ok").unwrap();
        let rt = codex.open_runtime_in(if crashed { "crashed" } else { "profile" });
        let _shutdown = ShutdownRuntime(rt.clone());

        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "second"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/start"), 1);
        assert_eq!(codex.count_rpc("thread/resume"), 1);
        assert!(page.session_notices.is_empty());
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "third"),
            Box::new(|| ()),
        );
        codex.wait_turn_complete(&rt, &project, &chat, 3);
        let turns = codex.sent_turns();
        assert!(turns.iter().all(|turn| turn["effort"] == "high"));
        let sent: Vec<&str> = turns
            .iter()
            .filter_map(|turn| turn["input"][0]["text"].as_str())
            .collect();
        assert!(
            sent[2].contains("\nAssistant: half an")
                && !sent[2].contains("User: ")
                && sent[2].ends_with("second"),
            "{sent:?}"
        );
        assert_eq!(sent[3], "third");
        let shown = &page.turns.as_slice()[0].items.as_slice()[0].content;
        assert!(matches!(shown, ItemContent::Text { text, .. } if text.as_str() == "second"));
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn a_message_sent_the_moment_an_answer_stops_or_ends_goes_once_and_alone() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    codex.send_during_the_turn(&rt, &project, &chat, "also this");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let turn = &page.turns.as_slice()[0];
    let (session, turn) = (turn.session_id.as_str(), turn.id.as_str());
    std::fs::write(codex.mode_file(), "ok").unwrap();
    rt.cancel_turn_async(
        project.clone(),
        chat.clone(),
        session.into(),
        turn.into(),
        "codex-app-server".into(),
    );
    for (completed, text) in [(2, "second"), (3, "third")] {
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), text),
            Box::new(|| ()),
        );
        codex.wait_turn_complete(&rt, &project, &chat, completed);
    }
    let turns = codex.sent_turns();
    let sent: Vec<_> = turns[2..].iter().map(|t| &t["input"][0]["text"]).collect();
    assert_eq!(sent, ["second", "third"]);
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn stopping_twice_at_once_ends_the_command_and_keeps_the_next_message() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    std::fs::write(codex.mode_file(), "busy_command").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "second"),
        Box::new(|| ()),
    );
    let runs = codex.base.join("command_runs");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !runs.exists()
        || current_session(&rt, &project, &chat).state
            != sage_acp_protocol::lifecycle::SessionState::Active
    {
        assert!(Instant::now() < deadline, "the command runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    let session = current_session(&rt, &project, &chat);
    let page = rt.load_chat_page(&project, &chat).unwrap();
    for _ in 0..2 {
        rt.cancel_turn_async(
            project.clone(),
            chat.clone(),
            session.id.as_str().into(),
            page.turns.as_slice()[0].id.as_str().into(),
            "codex-app-server".into(),
        );
    }
    std::fs::write(codex.mode_file(), "ok").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "next"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert!(page.session_notices.is_empty());
    while std::fs::remove_file(&runs).is_ok() {
        assert!(Instant::now() < deadline, "the command ended");
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn stopping_while_the_models_are_read_does_not_hold_up_the_next_message() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let project = rt.create_project(&codex.base.join("repo")).unwrap();
    let project = project.project.unwrap().id;
    let chat = rt.create_chat(&project).unwrap();
    std::fs::write(codex.mode_file(), "silent_models").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "first"),
        Box::new(|| ()),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while codex.count_rpc("model/list") == 0 {
        assert!(Instant::now() < deadline, "the models are being read");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(rt.cancel_pending_send(&chat));
    std::fs::write(codex.mode_file(), "ok").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "second"),
        Box::new(|| ()),
    );
    codex.wait_turn_complete(&rt, &project, &chat, 1);
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_stop_while_the_agent_starts_again_leaves_nothing_running() {
    for (mode, reached) in [
        ("ok", ""),
        ("slow_resume", "thread/resume"),
        ("slow_start", "turn/start"),
        ("busy", "turn/start"),
    ] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.stop_agent(&rt, &project, &chat);
        let before = codex.count_rpc(reached);
        std::fs::write(codex.mode_file(), mode).unwrap();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "stopped"),
            Box::new(|| ()),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        std::thread::sleep(Duration::from_millis(1));
        while mode != "ok" && codex.count_rpc(reached) == before
            || mode == "busy" && rt.is_send_in_flight(&chat)
        {
            assert!(Instant::now() < deadline, "{mode}: the agent starts again");
            std::thread::sleep(Duration::from_millis(5));
        }
        rt.cancel_pending_send(&chat);
        std::fs::write(codex.mode_file(), "ok").unwrap();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "next"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert!(page.turns.as_slice().iter().all(|t| t.state.is_terminal()));
        let last = codex.sent_turns().pop().unwrap()["input"][0]["text"].to_string();
        assert!(last.ends_with("next\""), "{mode}: {last}");
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[gpui::test]
fn a_message_typed_right_after_stop_is_not_added_to_the_stopped_answer(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    std::fs::write(codex.mode_file(), "ignores_stop").unwrap();
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    state.update(vcx, |s, cx| {
        assert!(s.is_chat_busy(&chat));
        s.cancel_active_send_or_turn(&chat, cx);
        assert!(!s.is_chat_busy(&chat));
        s.queue_prompt(&chat, "next".into(), cx);
        assert!(!s.queued_prompts[&chat][0].steering);
    });
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_stop_as_the_answer_starts_or_ends_shows_as_stopped_and_loses_nothing() {
    for (mode, next) in [("finishes", "next"), ("ignores_stop", "half an")] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.start_unfinished_turn(&rt, &project, &chat);
        let turn = rt.load_chat_page(&project, &chat).unwrap().turns.as_slice()[0].clone();
        std::fs::write(codex.mode_file(), mode).unwrap();
        rt.cancel_turn_async(
            project.clone(),
            chat.clone(),
            turn.session_id.as_str().into(),
            turn.id.as_str().into(),
            "codex-app-server".into(),
        );
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "next"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        let stopped = &page.turns.as_slice()[1];
        assert_eq!(
            stopped.terminal_reason.as_ref().map(|reason| reason.kind),
            Some(sage_acp_protocol::lifecycle::TurnTerminalReason::CancelledByUser)
        );
        let sent = codex.sent_turns()[2]["input"][0]["text"].to_string();
        assert!(sent.contains(next), "{mode}: {sent}");
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn an_agent_that_ignores_stop_or_dies_never_holds_the_chat() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    let turn = || rt.load_chat_page(&project, &chat).unwrap().turns.as_slice()[0].clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while turn().items.as_slice().len() < 2 {
        assert!(Instant::now() < deadline, "the answer started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let stopped = turn();
    std::fs::write(codex.mode_file(), "ignores_stop").unwrap();
    rt.cancel_turn_async(
        project.clone(),
        chat.clone(),
        stopped.session_id.as_str().into(),
        stopped.id.as_str().into(),
        "codex-app-server".into(),
    );
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "next"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert!(
        page.session_notices[0]
            .text
            .as_str()
            .contains("did not stop")
    );
    assert_eq!(codex.sent_turns()[2]["threadId"], "thr-parent");

    drop(shutdown);
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let mut events = rt.subscribe();
    let lists = codex.count_rpc("model/list");
    std::fs::write(codex.mode_file(), "silent_models").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "lost"),
        Box::new(|| ()),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while codex.count_rpc("model/list") < lists + 2 {
        assert!(Instant::now() < deadline, "the models are being read");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(codex.mode_file(), "stopped").unwrap();
    while !matches!(events.try_recv(), Ok(BackendEvent::SendFailed { .. })) {
        assert!(Instant::now() < deadline, "the message failed at once");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(codex.mode_file(), "ok").unwrap();
    rt.send_prompt_async(
        codex_prompt(&project, &chat, Some("high"), "later"),
        Box::new(|| ()),
    );
    let page = codex.wait_turn_complete(&rt, &project, &chat, 3);
    assert!(page.session_notices.is_empty());
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn a_conversation_that_cannot_be_reopened_says_so_and_keeps_trying() {
    for failure in ["damaged", "stops_while_loading"] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.stop_agent(&rt, &project, &chat);

        std::fs::write(codex.mode_file(), failure).unwrap();
        let mut events = rt.subscribe();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "second"),
            Box::new(|| ()),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        let error = loop {
            assert!(Instant::now() < deadline, "{failure}: the send failed");
            match events.try_recv() {
                Ok(BackendEvent::SendFailed { error, .. }) => break error,
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        assert!(
            error.contains("The agent could not reopen this conversation. Send again to retry"),
            "{failure}: {error}"
        );

        std::fs::write(codex.mode_file(), "ok").unwrap();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "second"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/start"), 1);
        assert_eq!(codex.count_rpc("thread/resume"), 2);
        assert!(page.session_notices.is_empty());
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn a_chat_that_already_lost_its_conversation_says_so() {
    for changed_harness in [false, true] {
        let codex = FakeCodex::install();
        let (project, chat) = {
            let rt = codex.open_runtime();
            let _shutdown = ShutdownRuntime(rt.clone());
            codex.chat_with_one_turn(&rt)
        };
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        rt.database()
            .write_connection()
            .unwrap()
            .execute_batch(if changed_harness {
                "DROP TRIGGER deny_agent_session_identity_mutation;
                 UPDATE agent_sessions SET binding_id='claude-code';"
            } else {
                "DROP TRIGGER deny_agent_session_identity_mutation;
                 DELETE FROM chat_session_heads;
                 UPDATE agent_sessions SET state='failed',external_session_id=NULL,
                   terminal_at=updated_at;"
            })
            .unwrap();
        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "second"),
            Box::new(|| ()),
        );
        codex.wait_turn_complete(&rt, &project, &chat, 2);
        rt.database()
            .write_connection()
            .unwrap()
            .execute_batch("DELETE FROM acp_session_surfaces;")
            .unwrap();
        codex.stop_agent(&rt, &project, &chat);
        std::fs::write(codex.mode_file(), "ok").unwrap();

        rt.send_prompt_async(
            codex_prompt(&project, &chat, Some("high"), "third"),
            Box::new(|| ()),
        );
        let page = codex.wait_turn_complete(&rt, &project, &chat, 3);
        assert_eq!(codex.count_rpc("thread/start"), 2);
        assert_eq!(page.session_notices.len(), 1);
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn p2_6_fork_restart_send_and_signed_out_refusal_contract() {
    let codex = FakeCodex::install();
    let repo = codex.base.join("repo");
    let mode_file = codex.mode_file();
    // Phase 1: send turn on parent, fork child1 and child2, then drop runtime (full restart).
    let (proj_id, child1_id, child2_id, left_archived) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let proj = rt.create_project(&repo).unwrap().project.unwrap();
        let parent_id = rt.create_chat(&proj.id).unwrap();
        rt.send_prompt_async(
            codex_prompt(&proj.id, &parent_id, None, "hello parent"),
            Box::new(|| ()),
        );
        let parent_page = codex.wait_turn_complete(&rt, &proj.id, &parent_id, 1);
        let turn1 = parent_page.turns.as_slice()[0].id.as_str().to_owned();
        let c1 = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .expect("fork child1");
        let c2 = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .expect("fork child2");
        let left_archived = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        let used_at_once = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        for (chat, turns) in [(&used_at_once, 2), (&parent_id, 2)] {
            rt.send_prompt_async(
                codex_prompt(&proj.id, chat, None, "right after the fork"),
                Box::new(|| ()),
            );
            codex.wait_turn_complete(&rt, &proj.id, chat, turns);
        }
        codex.stop_agent(&rt, &proj.id, &parent_id);
        std::fs::write(&mode_file, "slow_resume").unwrap();
        let page = rt.load_chat_page(&proj.id, &parent_id).unwrap();
        let latest = page
            .turns
            .as_slice()
            .iter()
            .max_by_key(|turn| turn.ordinal)
            .unwrap();
        let latest = latest.id.as_str();
        let resumes = codex.count_rpc("thread/resume");
        std::thread::scope(|scope| {
            let fork = scope.spawn(|| rt.fork_chat_from_turn(&proj.id, &parent_id, latest));
            while codex.count_rpc("thread/resume") == resumes {
                std::thread::sleep(Duration::from_millis(10));
            }
            rt.send_prompt_async(
                codex_prompt(&proj.id, &parent_id, None, "during the fork"),
                Box::new(|| ()),
            );
            fork.join()
                .unwrap()
                .expect("the fork outlives a new message");
        });
        codex.wait_turn_complete(&rt, &proj.id, &parent_id, 3);
        std::fs::write(&mode_file, "ok").unwrap();
        (proj.id, c1, c2, left_archived)
    };

    // Phase 2: restart runtime with -32600 no-rollout on child1 -> re-forks ONCE and succeeds.
    std::fs::write(&mode_file, "not_found").unwrap();
    let forks_before_not_found = codex.count_rpc("thread/fork");
    {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let session = current_session(&rt, &proj_id, &child1_id).id;
        assert_eq!(
            rt.settings().chat_access(session.as_str()).unwrap(),
            Some(M::WorkspaceWrite)
        );
        rt.send_prompt_async(
            codex_prompt(&proj_id, &child1_id, None, "after restart"),
            Box::new(|| ()),
        );
        let c1_page = codex.wait_turn_complete(&rt, &proj_id, &child1_id, 2);
        assert_eq!(
            codex.count_rpc("thread/fork") - forks_before_not_found,
            1,
            "P2-6: not-found resume error must trigger exactly ONE lazy re-fork"
        );
        assert_eq!(
            c1_page.sessions.as_slice().len(),
            2,
            "P3-1: in-place v41 rebind adds 0 extra session rows on child1 (parent + 1 child)"
        );
        std::fs::write(codex.base.join("thr-fork-4.writer"), "archived").unwrap();
        rt.send_prompt_async(
            codex_prompt(&proj_id, &left_archived, None, "unarchived"),
            Box::new(|| ()),
        );
        codex.wait_turn_complete(&rt, &proj_id, &left_archived, 2);
    }

    // Phase 3: restart runtime with -32000 sign-in required on child2 -> surfaces sign-in error, ZERO re-fork.
    std::fs::write(&mode_file, "signed_out").unwrap();
    let forks_before_auth = codex.count_rpc("thread/fork");
    {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let mut rx = rt.subscribe();
        rt.send_prompt_async(
            codex_prompt(&proj_id, &child2_id, None, "while signed out"),
            Box::new(|| ()),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut got_err = None;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(BackendEvent::SendFailed { chat_id, error, .. }) if chat_id == child2_id => {
                    got_err = Some(error);
                    break;
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
        let msg = got_err.expect("P2-6: signed-out resume error must emit SendError");
        assert!(
            msg.to_ascii_lowercase().contains("sign-in"),
            "P2-6: signed-out resume error must surface sign-in message, got: {msg}"
        );
        assert_eq!(
            codex.count_rpc("thread/fork"),
            forks_before_auth,
            "P2-6: signed-out resume error must NEVER trigger lazy re-fork"
        );
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

fn show_one_turn(
    cx: &mut TestAppContext,
    state: TurnState,
    contents: Vec<ItemContent>,
    collapse: bool,
) -> (std::path::PathBuf, &mut gpui::VisualTestContext) {
    let (base, rt, page) = one_turn_page(state, contents);
    let (_, vcx) = show_chat(cx, rt, page, collapse);
    (base, vcx)
}

fn one_turn_page(
    state: TurnState,
    contents: Vec<ItemContent>,
) -> (
    std::path::PathBuf,
    BackendRuntime,
    sage_acp_store::AcpChatPage,
) {
    use sage_acp_protocol::contract::{SageChatId, SageProjectId};

    let base = std::env::temp_dir().join(format!("sage-one-turn-{}", Uuid::new_v4()));
    let (profile, ws) = (base.join("profile"), base.join("ws"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();
    let cid = rt.create_chat(&proj.id).unwrap();
    let mut page = rt.load_chat_page(&proj.id, &cid).unwrap();
    let sid = SageAgentSessionId::parse("sess-one").unwrap();
    let tid = SageTurnId::parse("t-one").unwrap();
    let items = contents
        .into_iter()
        .enumerate()
        .map(|(idx, content)| ItemProjection {
            id: SageItemId::parse(format!("i-{idx}")).unwrap(),
            project_id: SageProjectId::parse(&proj.id).unwrap(),
            chat_id: SageChatId::parse(&cid).unwrap(),
            session_id: sid.clone(),
            turn_id: tid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: idx as u64 + 1,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1_000,
            updated_at: 4_000,
            terminal_at: Some(4_000),
            tool_state: None,
            content,
        })
        .collect();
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
            state,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1_000,
            updated_at: 4_000,
            terminal_at: None,
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new("items", items).unwrap(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        }],
    )
    .unwrap();
    (base, rt, page)
}

fn show_chat(
    cx: &mut TestAppContext,
    rt: BackendRuntime,
    page: sage_acp_store::AcpChatPage,
    collapse: bool,
) -> (
    gpui::Entity<sage_gpui::state::WorkbenchState>,
    &mut gpui::VisualTestContext,
) {
    let cid = page.chat_id.as_str().to_owned();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = sage_gpui::state::WorkbenchState::new(rt);
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(cid.clone());
        s.sidebar_collapsed = true;
        s.transcript_display.tool_turn_display = sage_workbench_store::ToolTurnDisplay::Grouped;
        s.transcript_display.auto_expand_reasoning = false;
        s.transcript_display.collapse_completed_tool_turns = collapse;
        s.chat_pages
            .insert(cid.clone(), LoadedChat { page, cache, view });
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    settle(vcx);
    (state, vcx)
}

fn settle(vcx: &mut gpui::VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

#[gpui::test]
fn empty_thought_renders_static_row_while_summarized_thought_toggles(cx: &mut TestAppContext) {
    let thought = |summary: &str| ItemContent::ThoughtSummary {
        summary: SafeText::new("thought", summary).unwrap(),
        duration_ms: Some(3_000),
        estimated_tokens: None,
    };
    let thoughts = vec![thought(" \n \n "), thought("Weighing the two options.")];
    let (base, vcx) = show_one_turn(cx, TurnState::Running, thoughts, false);

    // (row, chevron, body, toggles): only a Thought with a summary is a disclosure.
    for (row, chev, body, toggles) in [
        (
            "primary-t-i-0",
            "primary-t-i-0-chevron",
            "thought-md-primary-i-0-body",
            false,
        ),
        (
            "primary-t-i-1",
            "primary-t-i-1-chevron",
            "thought-md-primary-i-1-body",
            true,
        ),
    ] {
        let at = vcx.debug_bounds(row).expect(row).center();
        assert_eq!(vcx.debug_bounds(chev).is_some(), toggles, "{chev}");
        assert!(vcx.debug_bounds(body).is_none(), "{body} starts collapsed");
        vcx.simulate_click(at, gpui::Modifiers::default());
        settle(vcx);
        assert_eq!(
            vcx.debug_bounds(body).is_some(),
            toggles,
            "{body} after click"
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn a_message_sent_during_an_answer_stays_visible_between_the_folded_work(cx: &mut TestAppContext) {
    let words = |text: &str| SafeText::new("text", text).unwrap();
    let says = |role, text: &str| ItemContent::Text {
        role,
        text: words(text),
        phase: None,
    };
    let thought = || ItemContent::ThoughtSummary {
        summary: words("Checking"),
        duration_ms: Some(3_000),
        estimated_tokens: None,
    };
    let contents = [
        says(TextRole::User, "first request"),
        thought(),
        says(TextRole::Assistant, "first answer"),
        ItemContent::UserPrompt {
            text: words("sent during the answer"),
        },
        thought(),
        thought(),
        says(TextRole::Assistant, "last answer"),
    ];
    let answer = "wmd-primary-i-2";
    for (state, items, answer, last) in [
        (
            TurnState::Running,
            7,
            Some(answer),
            "turn-work-preview-t-one",
        ),
        (
            TurnState::Failed,
            7,
            Some(answer),
            "turn-work-hdr:closed:Worked for 3s · 2 actions",
        ),
        (
            TurnState::Failed,
            5,
            None,
            "turn-work-hdr:closed:Worked for 3s · 1 action",
        ),
    ] {
        let (base, vcx) = show_one_turn(cx, state, contents[..items].to_vec(), true);
        let mut shown_above = gpui::px(0.0);
        for part in [
            Some("user-prompt-primary-i-0"),
            Some("turn-work-hdr:closed:Worked · 1 action"),
            answer,
            Some("user-prompt-primary-i-3"),
            Some(last),
        ]
        .into_iter()
        .flatten()
        {
            let top = vcx.debug_bounds(part).expect(part).top();
            assert!(top > shown_above, "{part} is out of order while {state:?}");
            shown_above = top;
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[gpui::test]
fn work_after_an_accepted_plan_stays_below_it_and_the_answer_is_in_sight(cx: &mut TestAppContext) {
    let words = |text: &str| SafeText::new("text", text).unwrap();
    let says = |role, text: &str| ItemContent::Text {
        role,
        text: words(text),
        phase: None,
    };
    let thought = || ItemContent::ThoughtSummary {
        summary: words("Checking"),
        duration_ms: Some(3_000),
        estimated_tokens: None,
    };
    let steps = "1. Change one more file\n\n".repeat(60);
    let contents = vec![
        says(TextRole::User, "first request"),
        thought(),
        ItemContent::ToolCall {
            presentation: sage_acp_store::ToolPresentation::SwitchMode {
                label: SafeText::new("label", "Ready to code?").unwrap(),
                mode_id: None,
                mode_label: None,
                plan_markdown: Some(SafeText::new("plan", steps).unwrap()),
            },
            input_summary: None,
            output_summary: None,
        },
        thought(),
        ItemContent::UserPrompt {
            text: words("sent while it worked"),
        },
        thought(),
        says(TextRole::Assistant, "last answer"),
    ];
    let (base, rt, all) = one_turn_page(TurnState::Running, contents);
    let cid = all.chat_id.as_str().to_owned();
    let page_at = |count: usize, turn_state| {
        let mut page = all.clone();
        let mut turn = page.turns.as_slice()[0].clone();
        turn.state = turn_state;
        turn.items = BoundedVec::new("items", turn.items.as_slice()[..count].to_vec()).unwrap();
        page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
        page
    };
    let (state, vcx) = show_chat(cx, rt, page_at(2, TurnState::Running), true);
    for (count, turn_state) in [
        (3, TurnState::Running),
        (4, TurnState::Running),
        (5, TurnState::Running),
        (6, TurnState::Running),
        (7, TurnState::Completed),
    ] {
        let page = page_at(count, turn_state);
        state.update(vcx, |s, cx| {
            let loaded = s.chat_pages.get_mut(&cid).unwrap();
            loaded.page = page;
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
            s.projection_revision = s.projection_revision.wrapping_add(1);
            cx.notify();
        });
        settle(vcx);
    }
    let mut shown_above = vcx.debug_bounds("turn-row-t-one").unwrap().top();
    for part in [
        "transcript-plan-card-switch-primary-i-2",
        "user-prompt-primary-i-4",
        "turn-work-hdr:closed:Worked for 3s · 1 action",
    ] {
        let top = vcx.debug_bounds(part).expect(part).top();
        assert!(top > shown_above, "{part} is out of order");
        shown_above = top;
    }
    let answer_end = vcx.debug_bounds("turn-row-t-one").unwrap().bottom();
    let seen = vcx.debug_bounds("chat-scope-primary").unwrap();
    assert!(shown_above < answer_end && answer_end < seen.bottom());
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn a_chat_that_was_planning_still_plans_after_a_restart(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page, false);
        state.update(vcx, |s, _| s.set_plan_mode(&chat, true));
        (project, chat)
    };

    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    state.update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
    settle(vcx);
    vcx.simulate_input("add a file");
    vcx.simulate_keystrokes("enter");
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    let sent = codex.sent_turns();
    assert_eq!(sent[1]["collaborationMode"]["mode"], "plan", "{sent:?}");
    assert_eq!(sent[1]["sandboxPolicy"]["type"], "readOnly");

    state.update(vcx, |s, _| s.set_plan_mode(&chat, false));
    assert!(rt.settings().planning_chat_ids().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_plan_cut_off_by_a_restart_is_retried_as_a_plan(cx: &mut TestAppContext) {
    use sage_gpui::state::DRAFT_CHAT_KEY;
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(rt.clone()));
        state.update(cx, |s, _| s.set_plan_mode(DRAFT_CHAT_KEY, true));
        std::fs::write(codex.mode_file(), "busy").unwrap();
        let mut plan = codex_prompt(&project, &chat, Some("high"), "add a file");
        plan.access_mode = M::Plan;
        rt.send_prompt_async(plan, Box::new(|| ()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while codex.sent_turns().len() < 2 {
            assert!(Instant::now() < deadline, "sent: {}", codex.rpc_log());
            std::thread::sleep(Duration::from_millis(20));
        }
        (project, chat)
    };

    std::fs::write(codex.mode_file(), "ok").unwrap();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let cut_off = page.turns.as_slice()[0].clone();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    std::thread::sleep(Duration::from_millis(1100));
    state.update(vcx, |s, cx| {
        assert_eq!(s.composer_plan_modes.get(DRAFT_CHAT_KEY), Some(&true));
        assert_eq!(s.effective_access_mode_for(&chat, false), M::WorkspaceWrite);
        let (session, turn) = (cut_off.session_id.as_str(), cut_off.id.as_str());
        let prompt = sent_prompt(&cut_off, "add a file");
        s.retry_turn(chat.clone(), session.into(), turn.into(), prompt, cx);
    });
    settle(vcx);
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    let sent = codex.sent_turns();
    assert_eq!(sent[2]["collaborationMode"]["mode"], "plan", "{sent:?}");
    assert_eq!(sent[2]["sandboxPolicy"]["type"], "readOnly");
    let _ = std::fs::remove_dir_all(&codex.base);
}

fn sent_prompt(turn: &TurnProjection, text: &str) -> SentPrompt {
    let mut messages = turn.items.as_slice().iter().filter_map(|item| {
        let sent = match &item.content {
            ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } => text.as_str(),
            _ => return None,
        };
        (sent == text).then(|| SentPrompt::new(item.id.as_str(), text))
    });
    messages.next().unwrap()
}

fn noisy_picture(side: u32) -> Vec<u8> {
    let mut bitmap = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
    bitmap.extend([side.to_le_bytes(), side.to_le_bytes()].concat());
    bitmap.extend(b"\x01\0\x18\0");
    bitmap.resize(54, 0);
    let mut noise = 1_u32;
    bitmap.extend((0..side * side * 3).map(|_| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        noise.to_be_bytes()[0]
    }));
    sage_acp_service::transcode_clipboard_bmp_to_png(&bitmap).unwrap()
}

#[gpui::test]
fn retry_sends_the_same_picture_or_says_that_it_is_gone(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        codex.chat_with_one_turn(&rt)
    };
    let pictures_sent = || {
        let sent = codex.sent_turns();
        let last = sent.last().unwrap()["input"][1]["url"].as_str();
        (sent.len(), last.unwrap_or_default().to_owned())
    };
    let mut known = 1;
    for (side, restarts, is_sent) in [(8, true, true), (768, false, true), (800, true, false)] {
        let mut rt = codex.open_runtime();
        let mut shutdown = ShutdownRuntime(rt.clone());
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "like this");
        prompt.images = vec![(ImageMediaType::Png, noisy_picture(side))];
        rt.send_prompt_async(prompt, Box::new(|| ()));
        known += 1;
        codex.wait_turn_complete(&rt, &project, &chat, known);
        let first = pictures_sent();
        assert!(first.1.starts_with("data:image/"), "{side}");
        if restarts {
            drop(shutdown);
            rt = codex.open_runtime();
            shutdown = ShutdownRuntime(rt.clone());
        }
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let turn = page.turns.as_slice()[0].clone();
        let (state, vcx) = show_chat(cx, rt.clone(), page, false);
        std::thread::sleep(Duration::from_millis(1100));
        state.update(vcx, |s, cx| {
            let prompt = sent_prompt(&turn, "like this");
            let (session, turn) = (turn.session_id.as_str(), turn.id.as_str());
            s.retry_turn(chat.clone(), session.into(), turn.into(), prompt, cx);
        });
        settle(vcx);
        if is_sent {
            known += 1;
            codex.wait_turn_complete(&rt, &project, &chat, known);
            assert_eq!(pictures_sent(), (first.0 + 1, first.1), "{side} {restarts}");
        } else {
            let toasts = state.read_with(vcx, |s, _| s.toasts.clone());
            assert!(
                toasts.iter().any(|t| t.message.contains("not sent")),
                "{toasts:?}"
            );
            assert_eq!(pictures_sent(), first);
        }
        drop(shutdown);
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_message_sent_while_the_agent_asks_declines_the_request_and_reaches_the_agent(
    cx: &mut TestAppContext,
) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    state.update(vcx, |s, cx| {
        let picture = vec![(ImageMediaType::Png, noisy_picture(8))];
        let text = "count them instead".into();
        assert!(s.queue_prompt_with_plan_and_images(&chat, text, false, picture, cx));
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while codex.count_rpc("turn/steer") == 0 {
        assert!(Instant::now() < deadline, "{}", codex.rpc_log());
        settle(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = codex.rpc_log();
    let declined = log.find(r#""decision":"decline""#).expect("declined");
    assert!(declined < log.find("count them instead").unwrap(), "{log}");
    assert!(log.contains("data:image/png;base64,"), "{log}");

    codex.stop_agent(&rt, &project, &chat);
    std::fs::write(codex.mode_file(), "ok").unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    settle(vcx);
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let turn = page.turns.as_slice()[0].clone();
    let [first, second] =
        ["list the files", "count them instead"].map(|text| sent_prompt(&turn, text));
    let (session, turn) = (turn.session_id.as_str(), turn.id.as_str());
    let of_first = rt.pictures_sent_with_message(session, &first.message_id);
    assert!(of_first.unwrap().is_empty());
    state.update(vcx, |s, cx| {
        s.retry_turn(chat.clone(), session.into(), turn.into(), second, cx);
    });
    settle(vcx);
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    let retried = codex.sent_turns().last().unwrap()["input"].clone();
    assert!(
        retried[1]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png")
    );
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_typed_message_answers_an_open_question_and_reaches_the_agent_once(cx: &mut TestAppContext) {
    for (mode, already_answered, is_answer) in [
        ("asks_question", false, true),
        ("asks_question", true, false),
        ("asks_secret", false, false),
        ("asks_two", false, false),
    ] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_that_is_asked(&rt, mode);
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let target = (page.turns.as_slice().iter())
            .flat_map(|turn| turn.items.as_slice())
            .find_map(PermissionTarget::from_item)
            .unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page, false);
        vcx.executor().advance_clock(Duration::from_secs(1));
        state.update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
        settle(vcx);
        if already_answered {
            rt.resolve_permission(sage_acp_service::PermissionDecisionIntent {
                project_id: target.project_id,
                chat_id: target.chat_id,
                session_id: target.session_id,
                turn_id: target.turn_id,
                runtime_epoch: target.runtime_epoch,
                request_id: target.request_id,
                decision: sage_acp_protocol::permissions::PermissionDecision::DENY,
            })
            .unwrap();
        }
        vcx.simulate_input("postgres");
        vcx.simulate_keystrokes("enter");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !codex.rpc_log().contains("postgres") {
            assert!(Instant::now() < deadline, "{mode}: {}", codex.rpc_log());
            settle(vcx);
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        settle(vcx);
        let log = codex.rpc_log();
        assert_eq!(log.matches("postgres").count(), 1, "{mode}: {log}");
        let answered = log.contains(r#""answers":["user_note: postgres"]"#);
        assert_eq!(answered, is_answer, "{mode}: {log}");
        assert_eq!(codex.count_rpc("turn/steer"), usize::from(!is_answer));
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[test]
fn a_question_codex_asks_while_it_works_is_answered_during_the_turn() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks_while_working");
    let turn = || rt.load_chat_page(&project, &chat).unwrap().turns.as_slice()[0].clone();
    let targets = || -> Vec<_> {
        let turn = turn();
        (turn.items.as_slice().iter())
            .filter_map(PermissionTarget::from_item)
            .collect()
    };
    let [target] = targets().try_into().ok().expect("one card");
    let answers = serde_json::json!([{"questionId": "0", "selectedOption": "SQLite"}]);
    rt.resolve_permission(sage_acp_service::PermissionDecisionIntent {
        project_id: target.project_id,
        chat_id: target.chat_id,
        session_id: target.session_id,
        turn_id: target.turn_id,
        runtime_epoch: target.runtime_epoch,
        request_id: target.request_id,
        decision: sage_acp_protocol::permissions::PermissionDecision::Answer(
            serde_json::from_value(answers).unwrap(),
        ),
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while codex.count_rpc("turn/steer") == 0 {
        assert!(Instant::now() < deadline, "{}", codex.rpc_log());
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = codex.rpc_log();
    let steer = log
        .lines()
        .find(|line| line.contains("turn/steer"))
        .unwrap();
    let steer: serde_json::Value = serde_json::from_str(steer).unwrap();
    let text = steer["params"]["input"][0]["text"].as_str().unwrap();
    let reply = text
        .strip_prefix("<send_user_message_question_reply>")
        .and_then(|text| text.strip_suffix("</send_user_message_question_reply>"))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(reply).unwrap(),
        serde_json::json!([{
            "questionItemId": r#"["request_user_input_async","ask",0]"#,
            "question": "Which database?",
            "answer": "SQLite",
        }])
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(targets().is_empty());
    assert!(!turn().state.is_terminal(), "Codex works on");
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[test]
fn stopping_while_codex_waits_for_an_answer_ends_the_turn_as_stopped() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks_while_working");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let session = page.current_session_id.unwrap();
    let turn = page.turns.as_slice()[0].id.clone();
    rt.cancel_turn(
        &project,
        &chat,
        session.as_str(),
        turn.as_str(),
        "codex-app-server",
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let state = loop {
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let state = page.turns.as_slice()[0].state;
        if state.is_terminal() {
            break state;
        }
        assert!(Instant::now() < deadline, "{}", codex.rpc_log());
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(state, sage_acp_protocol::lifecycle::TurnState::Cancelled);
    assert_eq!(codex.count_rpc("turn/interrupt"), 1);
    assert!(rt.open_requests().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_plan_message_reaches_a_running_turn_only_while_that_turn_plans(cx: &mut TestAppContext) {
    for (running, reaches_it) in [(M::Plan, true), (M::Ask, false)] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let _shutdown = ShutdownRuntime(rt.clone());
        let (project, chat) = codex.chat_with_one_turn(&rt);
        std::fs::write(codex.mode_file(), "busy").unwrap();
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "look around");
        prompt.access_mode = running;
        rt.send_prompt_async(prompt, Box::new(|| ()));
        let page = codex.wait_half_an_answer(&rt, &project, &chat);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = rt.subscribe();
        let (state, vcx) = show_chat(cx, rt.clone(), page, false);
        state.update(vcx, |s, cx| {
            assert!(s.queue_prompt_with_plan(&chat, "tests too".into(), true, cx));
        });
        let answered = loop {
            assert!(Instant::now() < deadline, "{}", codex.rpc_log());
            match events.try_recv() {
                Ok(BackendEvent::SteerAccepted { .. }) => break true,
                Ok(BackendEvent::SteerFallback { .. }) => break false,
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        assert_eq!(answered, reaches_it, "{running:?}: {}", codex.rpc_log());
        assert_eq!(codex.count_rpc("turn/steer"), usize::from(reaches_it));
        let _ = std::fs::remove_dir_all(&codex.base);
    }
}

#[gpui::test]
fn a_message_reaches_the_turn_after_the_chat_changed_its_model(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    std::fs::write(codex.mode_file(), "two_models").unwrap();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    std::fs::write(codex.mode_file(), "busy").unwrap();
    let mut prompt = codex_prompt(&project, &chat, None, "look around");
    prompt.model_id = Some("gpt-own".into());
    rt.send_prompt_async(prompt, Box::new(|| ()));
    let page = codex.wait_half_an_answer(&rt, &project, &chat);
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    state.update(vcx, |s, cx| {
        assert_eq!(
            s.selection_for_chat(&chat).model_id.as_deref(),
            Some("gpt-own")
        );
        assert!(s.queue_prompt(&chat, "tests too".into(), cx));
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while codex.count_rpc("turn/steer") == 0 {
        assert!(Instant::now() < deadline, "{}", codex.rpc_log());
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn an_answer_typed_on_the_card_reaches_the_agent_by_enter_and_by_button(cx: &mut TestAppContext) {
    for mode in ["asks_choice", "asks_question"] {
        for by_button in [false, true] {
            let codex = FakeCodex::install();
            let rt = codex.open_runtime();
            let _shutdown = ShutdownRuntime(rt.clone());
            let (project, chat) = codex.chat_that_is_asked(&rt, mode);
            let page = rt.load_chat_page(&project, &chat).unwrap();
            let (state, vcx) = show_chat(cx, rt.clone(), page, false);
            vcx.executor().advance_clock(Duration::from_secs(1));
            settle(vcx);
            let asks_for_answer = |vcx: &mut gpui::VisualTestContext| {
                state.read_with(vcx, |s, _| {
                    let mut messages = s.message_list.messages.iter().chain(&s.toasts);
                    messages.any(|m| m.message.starts_with("Please answer"))
                })
            };
            let open = |vcx: &mut gpui::VisualTestContext, chat| {
                state.update(vcx, |s, cx| {
                    s.active_chat_id = chat;
                    cx.notify();
                });
            };
            let click = |vcx: &mut gpui::VisualTestContext, selector| {
                let at = vcx.debug_bounds(selector).expect(selector).center();
                vcx.simulate_click(at, gpui::Modifiers::default());
                settle(vcx);
            };
            if mode == "asks_question" {
                click(vcx, "q-submit-primary");
                assert!(asks_for_answer(vcx), "an empty answer is not sent");
                open(vcx, None);
                settle(vcx);
                assert!(!asks_for_answer(vcx), "the message stays with its chat");
                open(vcx, Some(chat.clone()));
                settle(vcx);
                vcx.executor().advance_clock(Duration::from_secs(1));
            }
            click(vcx, "q-reply");
            vcx.simulate_input("postgres");
            settle(vcx);
            if by_button {
                click(vcx, "q-submit-primary");
            } else {
                vcx.simulate_keystrokes("enter");
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while !codex.rpc_log().contains("postgres") {
                assert!(Instant::now() < deadline, "{mode}: {}", codex.rpc_log());
                settle(vcx);
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(200));
            settle(vcx);
            assert_eq!(codex.rpc_log().matches("postgres").count(), 1, "{mode}");
            assert!(
                !asks_for_answer(vcx),
                "the message leaves with the question"
            );
            let _ = std::fs::remove_dir_all(&codex.base);
        }
    }
}

#[gpui::test]
fn starting_an_approved_plan_ends_plan_mode_for_the_chat(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let mut target = (page.turns.as_slice().iter())
        .flat_map(|turn| turn.items.as_slice())
        .find_map(PermissionTarget::from_item)
        .unwrap();
    target.is_plan_approval = true;
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    state.update(vcx, |s, cx| {
        for harness in &mut s.harnesses {
            harness.access_modes.push(AccessModeCapability {
                id: M::Plan,
                label: M::Plan.label().into(),
                description: String::new(),
                fallback: false,
                session_mode_id: None,
            });
        }
        s.set_plan_mode(&chat, true);
        s.select_access_mode_for_chat(&chat, Some(M::Plan), cx);
        s.answer_request(
            &target,
            sage_acp_protocol::permissions::PermissionDecision::AllowOnce,
            None,
            cx,
        );
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !rt.settings().planning_chat_ids().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the saved switch goes off");
        settle(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    state.read_with(vcx, |s, _| {
        assert_ne!(s.composer_plan_modes.get(&chat), Some(&true));
        assert_eq!(s.selection_for_chat(&chat).access_mode, Some(M::Ask));
    });
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_codex_plan_changes_nothing_until_its_button_sends_it_once(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let mut events = rt.subscribe();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    let mut wait_for_turns = |vcx: &mut gpui::VisualTestContext, turns| {
        codex.wait_turn_complete(&rt, &project, &chat, turns);
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.read_with(vcx, |s, _| {
            s.is_chat_busy(&chat) || s.chat_pages[&chat].page.turns.as_slice().len() < turns
        }) {
            assert!(Instant::now() < deadline, "the window shows turn {turns}");
            while let Ok(event) = events.try_recv() {
                state.update(vcx, |s, cx| s.handle_backend_event(event, cx));
            }
            settle(vcx);
            std::thread::sleep(Duration::from_millis(20));
        }
        settle(vcx);
    };
    let button = |vcx: &mut gpui::VisualTestContext| {
        let item = state.read_with(vcx, |s, _| {
            s.chat_pages[&chat]
                .page
                .turns
                .as_slice()
                .iter()
                .flat_map(|turn| turn.items.as_slice())
                .find(|item| matches!(item.content, ItemContent::Plan { .. }))
                .map(|item| item.id.as_str().to_owned())
        });
        let item = item.expect("the plan is kept");
        let card = format!("transcript-plan-card-plan-primary-{item}");
        assert!(vcx.debug_bounds(card.leak()).is_some(), "the plan is shown");
        vcx.debug_bounds(format!("implement-plan-primary-{item}").leak())
    };

    state.update(vcx, |s, cx| {
        s.composer_plan_modes.insert(chat.clone(), true);
        s.dispatch_prompt_to_chat(Some(chat.clone()), "add a file".into(), true, cx)
            .unwrap();
    });
    wait_for_turns(vcx, 2);
    for (access, warns) in [(M::ReadOnly, true), (M::WorkspaceWrite, false)] {
        state.update(vcx, |s, cx| {
            s.select_access_mode_for_chat(&chat, Some(access), cx)
        });
        settle(vcx);
        assert_eq!(vcx.debug_bounds("plan-read-only-note").is_some(), warns);
    }
    state.update(vcx, |s, cx| {
        for harness in &mut s.harnesses {
            harness.access_modes.push(AccessModeCapability {
                id: M::Plan,
                label: M::Plan.label().into(),
                description: String::new(),
                fallback: false,
                session_mode_id: None,
            });
        }
        s.select_access_mode_for_chat(&chat, Some(M::Plan), cx);
    });
    settle(vcx);
    let at = button(vcx)
        .expect("a finished plan can be started")
        .center();
    vcx.simulate_click(at, gpui::Modifiers::default());
    vcx.simulate_click(at, gpui::Modifiers::default());
    wait_for_turns(vcx, 3);
    assert!(button(vcx).is_none(), "a started plan is not offered again");
    assert!(state.read_with(vcx, |s, _| !s.composer_plan_modes.contains_key(&chat)));

    let sent = codex.sent_turns();
    let [_, plan, implement] = sent.as_slice() else {
        panic!("the plan is sent once: {sent:?}");
    };
    assert_eq!(plan["collaborationMode"]["mode"], "plan");
    assert_eq!(plan["approvalPolicy"], "on-request");
    assert_eq!(plan["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(implement["collaborationMode"]["mode"], "default");
    assert_eq!(implement["sandboxPolicy"]["type"], "workspaceWrite");
    let text = implement["input"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Implement this plan:\n\n# Add a file"),
        "{text}"
    );

    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn a_note_about_an_agent_shows_only_while_it_is_true_for_the_selected_one(cx: &mut TestAppContext) {
    use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};

    let said = ItemContent::UserPrompt {
        text: SafeText::new("text", "add a file").unwrap(),
    };
    let (base, rt, mut page) = one_turn_page(TurnState::Completed, vec![said]);
    let chat = page.chat_id.as_str().to_owned();
    let notice = |text: &str| SessionNotice {
        identity: None,
        level: SessionNoticeLevel::Warning,
        diagnostic: false,
        text: sage_acp_protocol::contract::RequiredText::new("notice", text).unwrap(),
        source: None,
        usage_limit: None,
    };
    page.session_notices = vec![notice(sage_acp_core::CODEX_REFUSES_EDITS_START)];
    let (state, vcx) = show_chat(cx, rt, page, false);
    let mut show = |mode, edits: &str, plan| {
        let modes = [
            (M::ReadOnly, ""),
            (M::WorkspaceWrite, edits),
            (M::FullAccess, ""),
        ];
        let modes = modes.map(|(id, description)| AccessModeCapability {
            id,
            label: String::new(),
            description: description.into(),
            session_mode_id: None,
            fallback: false,
        });
        let codex = serde_json::json!({
            "id":"codex","name":"Codex","description":"","installState":"available",
            "source":"curated","transport":"acp","bindingId":"codex-app-server",
            "accountModelDiscovery":false,"accessModes":modes,"versionChecking":false
        });
        state.update(vcx, |s, cx| {
            s.harnesses = vec![serde_json::from_value(codex).unwrap()];
            s.composer_plan_modes.insert(chat.clone(), plan);
            s.select_access_mode_for_chat(&chat, Some(mode), cx);
        });
        settle(vcx);
        vcx.debug_bounds("session-notices-strip").is_some()
    };
    let refuses = sage_acp_core::CODEX_REFUSES_EDITS;
    assert!(show(M::WorkspaceWrite, refuses, false));
    assert!(!show(M::FullAccess, refuses, false));
    assert!(!show(M::ReadOnly, refuses, false));
    assert!(
        !show(M::WorkspaceWrite, refuses, true),
        "planning edits nothing"
    );
    assert!(!show(M::WorkspaceWrite, "", false), "a sandbox was set up");
    assert!(show(M::WorkspaceWrite, refuses, false));

    for (agent, shown) in [("Codex", true), ("Claude Code", false)] {
        let note = notice(&format!(
            "{agent} started a new conversation in this chat and does not remember the messages before it."
        ));
        state.update(vcx, |s, cx| {
            let loaded = s.chat_pages.get_mut(&chat).unwrap();
            loaded.page.session_notices = vec![note];
            cx.notify();
        });
        settle(vcx);
        let strip = vcx.debug_bounds("session-notices-strip");
        assert_eq!(strip.is_some(), shown, "{agent}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn a_usage_limit_goes_away_by_itself_when_it_resets(cx: &mut TestAppContext) {
    let said = ItemContent::UserPrompt {
        text: SafeText::new("text", "add a file").unwrap(),
    };
    let (base, rt, mut page) = one_turn_page(TurnState::Completed, vec![said]);
    let resets_at = sage_core::time::now_millis() / 1_000 + 3;
    let notice = serde_json::json!({
        "level": "warning", "source": null,
        "text": "You're close to your Claude 5-hour limit (98% used).",
        "usageLimit": {"provider": "Claude", "usedPercent": 98, "resetsAt": resets_at},
    });
    page.session_notices = vec![serde_json::from_value(notice).unwrap()];
    let (_state, vcx) = show_chat(cx, rt, page, false);
    let is_shown = |vcx: &mut gpui::VisualTestContext| {
        settle(vcx);
        vcx.debug_bounds("session-notices-strip").is_some()
    };
    assert!(is_shown(vcx));
    while sage_core::time::now_millis() < resets_at * 1_000 {
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.executor().advance_clock(Duration::from_secs(5));
    assert!(!is_shown(vcx));
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn stopping_an_open_question_leaves_no_retry_under_its_submit_button(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let _shutdown = ShutdownRuntime(rt.clone());
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks_question");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let turn = &page.turns.as_slice()[0];
    let submit = "q-submit-primary";
    let retry: &'static str = format!("err-retry-primary-{}", turn.id.as_str()).leak();
    let (state, vcx) = show_chat(cx, rt.clone(), page, false);
    let bounds_at_each_width = |vcx: &mut gpui::VisualTestContext, selector| {
        [1440.0, 1000.0, 720.0].map(|width| {
            vcx.simulate_resize(gpui::size(px(width), px(900.0)));
            settle(vcx);
            vcx.debug_bounds(selector).expect(selector)
        })
    };
    let submits = bounds_at_each_width(vcx, submit);

    state.update(vcx, |s, cx| s.cancel_active_send_or_turn(&chat, cx));
    let deadline = Instant::now() + Duration::from_secs(10);
    let page = loop {
        let page = rt.load_chat_page(&project, &chat).unwrap();
        if page.turns.as_slice()[0].state.is_terminal() {
            break page;
        }
        assert!(Instant::now() < deadline, "{}", codex.rpc_log());
        std::thread::sleep(Duration::from_millis(20));
    };
    state.update(vcx, |s, cx| {
        let mut cache = ChatViewModelCache::new();
        let view = cache.apply_page(&page).clone();
        let stopped = LoadedChat { page, cache, view };
        s.chat_pages.insert(chat.clone(), stopped);
        s.projection_revision += 1;
        cx.notify();
    });
    for (submit, retry) in submits.iter().zip(bounds_at_each_width(vcx, retry)) {
        assert!(retry.right() < submit.left(), "{retry:?} under {submit:?}");
    }
    let _ = std::fs::remove_dir_all(&codex.base);
}

#[gpui::test]
fn the_chat_scrolls_to_the_message_button_the_keyboard_reaches(cx: &mut TestAppContext) {
    let prompt = ItemContent::UserPrompt {
        text: SafeText::new("text", "count").unwrap(),
    };
    let long = (1..200).map(|n| format!("Line {n}.\n\n"));
    let answer = ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", long.collect::<String>()).unwrap(),
        phase: None,
    };
    let (base, rt, page) = one_turn_page(TurnState::Completed, vec![prompt, answer]);
    let (_state, vcx) = show_chat(cx, rt, page, false);
    let prompt_is_shown = |vcx: &mut gpui::VisualTestContext| {
        let prompt = vcx.debug_bounds("user-prompt-primary-i-0").expect("prompt");
        prompt.top() > px(40.0)
    };
    assert!(!prompt_is_shown(vcx), "the chat opens at its end");
    let reached = (0..60).any(|_| {
        vcx.update(|window, cx| window.focus_next(cx));
        let keystroke = gpui::Keystroke::parse("tab").unwrap();
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        settle(vcx);
        prompt_is_shown(vcx)
    });
    assert!(reached);
    let _ = std::fs::remove_dir_all(&base);
}
