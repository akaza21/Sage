use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::chat_turns::{loaded, turn};
use crate::project_with_chat::ProjectWithChat;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{
    AppContext as _, Entity, Hsla, Modifiers, TestAppContext, VisualTestContext, point, px,
};
use gpui_component::text::TextViewState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode as M};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, RequiredText, RuntimeEpoch, SafeText,
    SageRootId, SageServerRequestId,
};
use sage_acp_protocol::intent::session_event::{
    SessionNotice, SessionNoticeLevel, UsageLimitNotice,
};
use sage_acp_protocol::intent::{
    BindingId, CapabilitySnapshotV1, ImageMediaType, ImageSource, PermissionOptionKind,
    RewindCapability, RewindEffects, RewindTargets, SafeResourceLocation, SafeResourceRef,
    ToolCategory,
};
use sage_acp_protocol::lifecycle::{
    ItemLifecycle, Residency, ServerRequestState, SessionState, ToolState, TurnState,
    TurnTerminalReason,
};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{
    AcpChatPage, ItemContent, PENDING_CAPABILITIES_JSON, PermissionRequestSource, PlanEntry,
    PlanEntryState, SessionProjection, TextRole, ToolPresentation, TurnProjection, hex_digest,
};
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_domain::harness::HarnessDefinition;
use sage_gpui_chat::agent::annotations::ScopedAnnotationMarks;
use sage_gpui_chat::agent::artifact_surface::merge_chat_artifacts;
use sage_gpui_chat::agent::selectable_md::{
    ActiveSelectionScope, ChatScopeSlot, SelectionScope, count_text_view_find_matches, mark_ranges,
    preprocess_chat_markdown,
};
use sage_gpui_chat::agent::transcript_format::{
    PlanProceedGate, build_plan_proceed_prompt, resolve_harness_switch_access_mode,
    should_show_plan_proceed,
};
use sage_gpui_chat::agent::{
    RenderedFindRegistry, TurnActionInput, TurnMessageActions, UserBubbleSegment,
    parse_user_bubble_segments, resolve_turn_message_actions,
};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, RuntimeEvent, SendPromptRequest};
use sage_gpui_core::state::{
    CitationSource, ComposerCitationMeta, PermissionTarget, SentPrompt, SubagentTranscriptRequest,
    WorkbenchState,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_shell::shell::WorkbenchView;
use sage_host_protocol::event::HostEvent;
use sage_test_support::TestTempDir;
use sage_workbench_store::ProjectRegistryStore as _;

#[test]
fn line_breaks_are_kept_and_code_and_tables_stay_as_written() {
    assert_eq!(preprocess_chat_markdown("1\n2\n3"), "1  \n2  \n3");
    let code_and_table = "```text\n+---+\n| a |\n```\n\n| Flag | Value |\n| --- | --- |\n| a | 1 |";
    assert_eq!(preprocess_chat_markdown(code_and_table), code_and_table);
    for (written, shown) in [
        (
            "![a map](docs/map.png)",
            "![a map](docs/map.png) [a map](docs/map.png)",
        ),
        (
            "![](docs/map (1).png) end",
            "![](docs/map (1).png) [map (1).png](docs/map (1).png) end",
        ),
        (
            "[![CI](ci.png)](https://ci.test)",
            "[![CI](ci.png) CI](https://ci.test)",
        ),
        (
            "`![a](b)` ![x](data:image/png;base64,AA==)",
            "`![a](b)` ![x](data:image/png;base64,AA==)",
        ),
        ("Stop![1", "Stop![1"),
    ] {
        assert_eq!(preprocess_chat_markdown(written), shown);
    }
}

#[gpui::test]
fn the_line_above_a_list_keeps_its_size_while_the_next_entry_arrives(cx: &mut TestAppContext) {
    let mut height = |text: &str, lifecycle| {
        let (_folder, rt, mut page) = empty_chat();
        let said = vec![(None, says(TextRole::Assistant, text))];
        let mut running = turn(&page, 1, TurnState::Running, said);
        let mut item = running.items.as_slice()[0].clone();
        item.lifecycle = lifecycle;
        running.items = BoundedVec::new("items", vec![item]).unwrap();
        page.turns = BoundedVec::new("turns", vec![running]).unwrap();
        let (_, vcx) = show_chat(cx, rt, page);
        vcx.debug_bounds("md-primary-item-1-0").unwrap().size.height
    };
    let list = "- one\n- two";
    let shown = height(list, ItemLifecycle::Started);
    for underline in ["\n  -", "\n  --", "\n  ="] {
        let text = format!("{list}{underline}");
        assert_eq!(
            height(&text, ItemLifecycle::Started),
            shown,
            "{underline:?}"
        );
    }
    assert!(height("- one\n- two\n  ---", ItemLifecycle::Completed) > shown);
}

#[gpui::test]
fn find_counts_the_text_that_is_shown_and_not_its_markup(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let source = preprocess_chat_markdown(
        "See [the guide](https://example.com/needle) with **bold**.\n\
         Also check **Guide** here.\n\
         ```rust\nlet guide = \"needle\";\n```",
    );
    let shown = cx.new(|cx| TextViewState::markdown(&source, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        for (query, count) in [("needle", 1), ("guide", 3), ("**", 0)] {
            assert_eq!(
                count_text_view_find_matches(&shown, query, cx),
                count,
                "{query}"
            );
        }
    });
}

#[test]
fn only_a_plan_that_ended_well_and_is_not_done_can_go_on() {
    let open_plan = PlanProceedGate {
        is_latest_prompt: true,
        chat_running: false,
        vm_failed: false,
        vm_stopped: false,
        has_failure_item: false,
        turn_state: TurnState::Completed,
        has_terminal_reason: false,
        done: 1,
        total: 3,
    };
    assert!(should_show_plan_proceed(open_plan));
    let blocked_by: [fn(&mut PlanProceedGate); 8] = [
        |plan| plan.is_latest_prompt = false,
        |plan| plan.chat_running = true,
        |plan| plan.vm_failed = true,
        |plan| plan.vm_stopped = true,
        |plan| plan.has_failure_item = true,
        |plan| plan.turn_state = TurnState::Cancelled,
        |plan| plan.has_terminal_reason = true,
        |plan| plan.done = 3,
    ];
    for block in blocked_by {
        let mut plan = open_plan;
        block(&mut plan);
        assert!(!should_show_plan_proceed(plan), "{plan:?}");
    }

    let steps = [
        ("Inspect logs", PlanEntryState::Completed),
        ("Patch parser", PlanEntryState::InProgress),
        ("Run tests", PlanEntryState::Pending),
    ]
    .map(|(label, state)| PlanEntry {
        label: words(label),
        state,
    });
    let prompt = build_plan_proceed_prompt(&steps);
    assert!(prompt.contains("- Patch parser") && prompt.contains("- Run tests"));
    assert!(!prompt.contains("Inspect logs"));
}

fn agent(binding: &str, name: &str, access_modes: &[AccessModeCapability]) -> HarnessDefinition {
    serde_json::from_value(serde_json::json!({
        "id": name, "name": name, "description": "", "installState": "available",
        "source": "curated", "transport": "acp", "bindingId": binding,
        "accountModelDiscovery": false, "accessModes": access_modes, "versionChecking": false
    }))
    .unwrap()
}

#[test]
fn another_agent_keeps_the_access_mode_or_says_what_it_uses_instead() {
    let modes = |modes: &[(M, &str)]| -> Vec<_> {
        let modes = modes.iter().map(|(id, label)| AccessModeCapability {
            id: *id,
            label: (*label).to_owned(),
            description: String::new(),
            session_mode_id: None,
            fallback: *id == M::ReadOnly,
        });
        modes.collect()
    };
    let read_only = (M::ReadOnly, "Read-only");
    let edits = (M::WorkspaceWrite, "Workspace edits");
    let auto = (M::Auto, "Auto");
    for (binding, offered, chosen, notice) in [
        ("claude-code-sdk", vec![read_only, auto], M::Auto, None),
        (
            "pi-rpc",
            vec![read_only, (M::Ask, "Supervised")],
            M::Ask,
            Some("Supervised"),
        ),
        (
            "codex-app-server",
            vec![read_only, edits],
            M::WorkspaceWrite,
            Some("Workspace edits"),
        ),
        (
            "codex-app-server",
            vec![read_only, edits, auto],
            M::WorkspaceWrite,
            Some("choose Auto again for"),
        ),
    ] {
        let next = agent(binding, "Next", &modes(&offered));
        let switched = resolve_harness_switch_access_mode(M::Auto, Some(&next));
        assert_eq!(switched.resolved_mode, chosen, "{offered:?}");
        assert_eq!(switched.changed, notice.is_some(), "{offered:?}");
        let told = switched.notice.unwrap_or_default();
        assert!(told.contains(notice.unwrap_or_default()), "{told}");
    }
    let mut unsandboxed = modes(&[read_only, edits, (M::AcceptEdits, "Auto-accept edits")]);
    unsandboxed[1].description = sage_acp_core::CODEX_REFUSES_EDITS.into();
    let unsandboxed = agent("codex-app-server", "Codex", &unsandboxed);
    for chosen in [M::Auto, M::WorkspaceWrite] {
        let works = resolve_harness_switch_access_mode(chosen, Some(&unsandboxed));
        assert_eq!(works.resolved_mode, M::AcceptEdits);
    }
    let unknown = resolve_harness_switch_access_mode(M::Auto, None);
    assert_eq!((unknown.resolved_mode, unknown.changed), (M::Auto, false));
}

fn words<const N: usize>(text: &str) -> SafeText<N> {
    SafeText::new("text", text).unwrap()
}

fn says(role: TextRole, text: &str) -> ItemContent {
    ItemContent::Text {
        role,
        text: words(text),
        phase: None,
    }
}

fn empty_chat() -> (TestTempDir, BackendRuntime, AcpChatPage) {
    let ProjectWithChat {
        folder,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let page = runtime.load_chat_page(&project.id, &chat).unwrap();
    (folder, runtime, page)
}

#[test]
fn only_finished_diagrams_and_notes_of_a_chat_become_artifacts() {
    let (_folder, _rt, page) = empty_chat();
    let artifacts = |state, contents: &[ItemContent]| {
        let contents = contents.iter().cloned().map(|content| (None, content));
        let shown = loaded(
            page.clone(),
            vec![turn(&page, 1, state, contents.collect())],
        );
        let artifacts = merge_chat_artifacts(&[], Some(&shown), &[], &[]).into_iter();
        artifacts.map(|artifact| artifact.kind).collect::<Vec<_>>()
    };
    let says = |text| says(TextRole::Assistant, text);
    let reply = says("# Summary\n\n```rust\nfn main() {}\n```\n");
    let diagram = says("```mermaid\nflowchart TD\n  A --> B\n```");
    let cut_off = says("# Half\n\n```mermaid\nflowchart TD\n  A -->");
    let picture = says("<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>");
    let note = ItemContent::ExtensionMessage {
        label: words("Audit note"),
        text: words("Details"),
        details: None,
    };
    assert_eq!(
        artifacts(
            TurnState::Completed,
            &[reply, diagram.clone(), picture, note]
        ),
        ["Note", "Diagram", "Diagram"]
    );
    for state in [
        TurnState::Cancelled,
        TurnState::Failed,
        TurnState::Interrupted,
    ] {
        let kept = artifacts(state, &[diagram.clone(), cut_off.clone()]);
        assert_eq!(kept, ["Diagram"], "{state:?}");
    }
}

fn update_turns(
    state: &Entity<WorkbenchState>,
    vcx: &mut VisualTestContext,
    turns: Vec<TurnProjection>,
) {
    state.update(vcx, |s, cx| {
        let chat = s.active_chat_id.clone().unwrap();
        let page = (*s.chat_pages[&chat].page).clone();
        s.chat_pages.insert(chat, loaded(page, turns));
        s.projection_revision += 1;
        cx.notify();
    });
    settle(vcx);
}

fn wheel(vcx: &mut VisualTestContext, distance: f32) {
    let chat = vcx.debug_bounds("chat-scope-primary").unwrap();
    vcx.simulate_event(gpui::ScrollEvent {
        position: chat.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(distance))),
        ..Default::default()
    });
}

#[gpui::test]
fn find_goes_to_a_match_on_enter_and_never_moves_the_chat_later(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let paragraph = "Notes about persistence and routing.\n\n".repeat(60);
    let text = format!("{paragraph}A xylophone.\n\n{paragraph}");
    let with_text = |page: &AcpChatPage, text: &str| {
        let content = (None, says(TextRole::Assistant, text));
        vec![turn(page, 1, TurnState::Completed, vec![content])]
    };
    page.turns = BoundedVec::new("turns", with_text(&page, &text)).unwrap();
    let item = page.turns.as_slice()[0].items.as_slice()[0].id.clone();
    let (state, vcx) = show_chat(cx, rt, page.clone());
    let text_top = |vcx: &mut VisualTestContext| {
        settle(vcx);
        let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
        vcx.read(|cx| {
            let views = RenderedFindRegistry::views_for_item(scope, item.as_str(), cx);
            f32::from(views[0].1.read(cx).bounds().top())
        })
    };
    let find = |vcx: &mut VisualTestContext, typed: &str| {
        vcx.simulate_input(typed);
        vcx.simulate_keystrokes("enter");
        vcx.executor().advance_clock(Duration::from_millis(150));
        settle(vcx);
    };
    let at_the_end = text_top(vcx);
    state.update(vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    settle(vcx);
    vcx.simulate_input("xylophone");
    settle(vcx);
    vcx.executor().advance_clock(Duration::from_millis(150));
    settle(vcx);
    let at_the_match = text_top(vcx);
    assert!(at_the_match > at_the_end + 400.0);
    vcx.simulate_keystrokes(&["backspace"; 9].join(" "));
    find(vcx, "");
    assert!((text_top(vcx) - at_the_match).abs() < 24.0);

    find(vcx, "zebra");
    wheel(vcx, -25_000.0);
    let before = text_top(vcx);
    let with_match = text.replacen("Notes", "Zebra", 1);
    update_turns(&state, vcx, with_text(&page, &with_match));
    assert!((text_top(vcx) - before).abs() < 24.0);

    vcx.simulate_keystrokes(&["backspace"; 5].join(" "));
    find(vcx, "routing");
    let at_the_first = text_top(vcx);
    vcx.simulate_keystrokes("shift-enter");
    assert!(text_top(vcx) < at_the_first - 1_000.0);

    vcx.simulate_resize(gpui::size(px(320.0), px(900.0)));
    settle(vcx);
    let bar = vcx.debug_bounds("chat-find-bar").unwrap();
    let input = vcx.debug_bounds("chat-find-input").unwrap();
    let magnifier_and_gaps = px(36.0);
    assert!(
        input.left() >= bar.left() + magnifier_and_gaps,
        "{input:?} in {bar:?}"
    );

    state.update(vcx, |s, cx| {
        s.active_chat_id = Some("another-chat".into());
        cx.notify();
    });
    settle(vcx);
    assert!(vcx.debug_bounds("chat-find-bar").is_none());
}

#[gpui::test]
fn a_diagram_that_gets_its_size_late_never_moves_the_text_below_it(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let steps = (0..9).map(|step| format!("S{step}[Late step {step}] --> S{}\n", step + 1));
    let diagram = format!("```mermaid\nflowchart TD\n{}```", steps.collect::<String>());
    let notes = "Notes about persistence.\n\n".repeat(60);
    let content = (
        None,
        says(TextRole::Assistant, &format!("{notes}{diagram}\n\n{notes}")),
    );
    let turns = vec![turn(&page, 1, TurnState::Completed, vec![content])];
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let item = page.turns.as_slice()[0].items.as_slice()[0].id.clone();
    let (_state, vcx) = show_chat(cx, rt, page);
    let picture: &'static str = format!("md-primary-{}-m1-diag-img", item.as_str()).leak();
    let text_below = |vcx: &mut VisualTestContext| {
        let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
        vcx.read(|cx| {
            let views = RenderedFindRegistry::views_for_item(scope, item.as_str(), cx);
            f32::from(views[1].1.read(cx).bounds().top())
        })
    };
    let mut steps_with_picture = 0;
    for step in 0..80 {
        let before = text_below(vcx);
        wheel(vcx, 40.0);
        settle(vcx);
        let moved = text_below(vcx) - before;
        assert!((moved - 40.0).abs() < 2.0, "step {step} moved {moved}");
        steps_with_picture += usize::from(vcx.debug_bounds(picture).is_some());
        if steps_with_picture == 5 {
            return;
        }
    }
    panic!("the diagram was never drawn");
}

fn add_finished_turns(rt: &BackendRuntime, page: &AcpChatPage, count: u32, role: &str) {
    let (project, chat) = (page.project_id.as_str(), page.chat_id.as_str());
    let message = format!(
        r#"{{"kind":"text","payload":{{"role":"{role}","text":"A message of the history"}}}}"#
    );
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           capabilities_json,state,residency,created_at,updated_at)
         VALUES('session','{project}','{chat}',0,'agent',printf('%064d',0),'{PENDING_CAPABILITIES_JSON}',
           'ready','cold',1,1);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{count})
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
         SELECT 'turn-'||i,'{project}','{chat}','session',1,i,'intent-'||i,'completed','correlated',i,i,i
         FROM n;
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
           origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,
           revision,created_at,updated_at,terminal_at)
         SELECT 'item-'||id,project_id,chat_id,session_id,id,1,1,'primary','text','completed',id,
           '{message}',{},'{}',0,1,1,1 FROM turns;
         INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
           item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         SELECT project_id,chat_id,session_id,COUNT(*),COUNT(*),SUM(payload_bytes),0,0,
           SUM(payload_bytes),1 FROM items;
         PRAGMA foreign_keys=ON;",
        message.len(),
        hex_digest(message.as_bytes()),
    ))
    .unwrap();
}

#[gpui::test]
fn scrolling_through_a_long_history_never_jumps(cx: &mut TestAppContext) {
    let (_folder, rt, page) = empty_chat();
    add_finished_turns(&rt, &page, 150, "user");
    let page = rt
        .load_chat_page(page.project_id.as_str(), page.chat_id.as_str())
        .unwrap();
    let first_loaded = 150 - page.turns.as_slice().len() + 1;
    assert!(page.next_cursor.is_some());
    let (_state, vcx) = show_chat(cx, rt, page);
    vcx.simulate_resize(gpui::size(px(900.0), px(520.0)));
    settle(vcx);
    let top_of = |vcx: &mut VisualTestContext, turn: usize| {
        let row: &'static str = format!("turn-row-turn-{turn}").leak();
        vcx.debug_bounds(row).map(|row| f32::from(row.top()))
    };
    let draw = |vcx: &mut VisualTestContext| {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    };

    while top_of(vcx, first_loaded).is_none_or(|top| top < -260.0) {
        wheel(vcx, 120.0);
        draw(vcx);
    }
    assert_eq!(top_of(vcx, first_loaded - 1), None);
    let anchor = first_loaded + 3;
    let before = top_of(vcx, anchor).unwrap();
    wheel(vcx, 140.0);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    wheel(vcx, 90.0);
    settle(vcx);
    assert!(top_of(vcx, first_loaded - 1).is_some(), "loaded on the way");
    let moved = top_of(vcx, anchor).unwrap() - before;
    assert!((190.0..=310.0).contains(&moved), "{moved}");

    let newest_is_unloaded =
        |vcx: &mut VisualTestContext| vcx.debug_bounds("jump-latest-primary").is_some();
    for _ in 0..24 {
        if !newest_is_unloaded(vcx) {
            wheel(vcx, 6_000.0);
            settle(vcx);
        }
    }
    assert!(newest_is_unloaded(vcx));
    let mut shown: Option<(usize, f32)> = None;
    for _ in 0..40 {
        wheel(vcx, -800.0);
        draw(vcx);
        if let Some((turn, before)) = shown
            && let Some(after) = top_of(vcx, turn)
        {
            let moved = before - after;
            assert!((-1.0..=801.0).contains(&moved), "jumped by {moved}");
        }
        let visible = (91..=150).rev().find_map(|turn| {
            let top = top_of(vcx, turn)?;
            (80.0..=440.0).contains(&top).then_some((turn, top))
        });
        shown = visible.or(shown);
        let jump = vcx.debug_bounds("jump-latest-primary");
        if jump.is_some_and(|jump| jump.top() < px(620.0)) {
            break;
        }
    }
    let (turn, before) = shown.expect("a message near the end is shown");
    wheel(vcx, -120.0);
    settle(vcx);
    let after = top_of(vcx, turn).expect("a shown message stays loaded");
    assert!((before - after).abs() <= 220.0, "{before} {after}");
}

#[gpui::test]
fn page_keys_work_after_the_message_you_clicked_is_unloaded(cx: &mut TestAppContext) {
    let (_folder, rt, page) = empty_chat();
    add_finished_turns(&rt, &page, 150, "assistant");
    let page = rt
        .load_chat_page(page.project_id.as_str(), page.chat_id.as_str())
        .unwrap();
    let (_state, vcx) = show_chat(cx, rt, page);
    let clicked = "md-primary-item-turn-150";
    let text = vcx.debug_bounds(clicked).unwrap().origin;
    vcx.simulate_click(text + point(px(20.0), px(8.0)), Modifiers::none());
    for _ in 0..60 {
        if vcx.debug_bounds("jump-latest-primary").is_none() {
            wheel(vcx, 6_000.0);
            settle(vcx);
        }
    }
    assert!(vcx.debug_bounds("jump-latest-primary").is_some());
    assert_eq!(vcx.debug_bounds(clicked), None);
    let shown = (1..=150).find_map(|turn| {
        let row: &'static str = format!("turn-row-turn-{turn}").leak();
        let top = vcx.debug_bounds(row)?.top();
        (top > px(80.0)).then_some((row, top))
    });
    let (row, before) = shown.unwrap();
    vcx.simulate_keystrokes("pagedown");
    settle(vcx);
    let after = vcx.debug_bounds(row).map(|row| row.top());
    assert!(after.is_none_or(|after| after < before - px(100.0)));
}

#[gpui::test]
fn a_mark_for_every_message_you_sent_leads_to_it(cx: &mut TestAppContext) {
    let (_folder, rt, page) = empty_chat();
    add_finished_turns(&rt, &page, 150, "user");
    let page = rt.load_chat_page(page.project_id.as_str(), page.chat_id.as_str());
    let (state, vcx) = show_chat(cx, rt, page.unwrap());
    vcx.update(|_, cx| {
        cx.set_reduce_motion(true);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    vcx.simulate_resize(gpui::size(px(900.0), px(1200.0)));
    settle(vcx);
    let selector = |turn: usize| format!("user-prompt-primary-item-turn-{turn}").leak() as &str;
    let below_top = |vcx: &mut VisualTestContext, turn: usize| {
        let chat = vcx.debug_bounds("chat-scope-primary");
        let chat = chat
            .or_else(|| vcx.debug_bounds("subagent-transcript-scroll"))
            .unwrap();
        let message = vcx.debug_bounds(selector(turn))?;
        Some(f32::from(message.top() - chat.top()))
    };
    let arrive = |vcx: &mut VisualTestContext, turn: usize| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            settle(vcx);
            let top = below_top(vcx, turn);
            if top.is_some_and(|top| (18.0..=34.0).contains(&top)) {
                break;
            }
            assert!(Instant::now() < deadline, "message {turn} is at {top:?}");
        }
    };
    let point_at = |vcx: &mut VisualTestContext, turn: usize| {
        let marks = vcx.debug_bounds("message-marks-primary").unwrap();
        let share = (turn as f32 - 0.5) / 150.0;
        let y = marks.top() + px(8.0) + (marks.size.height - px(16.0)) * share;
        let at = point(marks.center().x, y);
        vcx.simulate_mouse_move(at, None, Modifiers::default());
        settle(vcx);
        assert!(vcx.debug_bounds("message-card-primary").is_some());
        at
    };

    for turn in [75, 1, 125, 30] {
        let at = point_at(vcx, turn);
        vcx.simulate_click(at, Modifiers::default());
        arrive(vcx, turn);
    }
    assert!(below_top(vcx, 29).is_some() && below_top(vcx, 31).is_some());
    let answer = point_at(vcx, 60);
    vcx.simulate_click(answer, Modifiers::default());
    let changed_mind = point_at(vcx, 90);
    vcx.simulate_click(changed_mind, Modifiers::default());
    arrive(vcx, 90);
    click(vcx, "previous-message-primary");
    arrive(vcx, 89);
    vcx.simulate_keystrokes("alt-down alt-down");
    arrive(vcx, 91);

    click(vcx, "newest-message-primary");
    settle(vcx);
    assert!(below_top(vcx, 150).is_some());
    assert!(vcx.debug_bounds("newest-message-primary").is_none());
    vcx.simulate_mouse_move(point(px(450.0), px(300.0)), None, Modifiers::default());
    settle(vcx);
    let mut presses = 0;
    while vcx.debug_bounds("message-card-primary").is_none() {
        presses += 1;
        assert!(presses < 60, "Tab reaches the marks");
        let before = vcx.update(|window, cx| window.focused(cx));
        vcx.simulate_keystrokes("tab");
        if vcx.update(|window, cx| window.focused(cx)) == before {
            vcx.update(|window, cx| window.focus_next(cx));
        }
        settle(vcx);
    }
    vcx.simulate_keystrokes("home down enter");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    vcx.simulate_event(gpui::KeyUpEvent { keystroke });
    arrive(vcx, 2);

    vcx.simulate_keystrokes("alt-end");
    settle(vcx);
    let mut identity = sage_ui_model::resolve_native_identity(None, None, None, &[]);
    identity.origin = sage_ui_model::SubagentOrigin::SageRun;
    state.update(vcx, |s, cx| {
        let chat = s.active_chat_id.clone().unwrap();
        let shown_as_subagent = SubagentTranscriptRequest {
            parent_chat_id: chat.clone(),
            item_id: "item".into(),
            child_thread_id: chat,
            role_label: "Worker".into(),
            identity,
            ui_state: sage_ui_model::SubagentUiState::Completed,
            state_reason: None,
            stalled: false,
        };
        s.open_subagent_transcript(shown_as_subagent, cx);
    });
    wait_while("the subagent to be loaded", || {
        settle(vcx);
        vcx.debug_bounds("sub-turn-row-turn-150").is_none()
    });
    vcx.simulate_keystrokes("alt-end");
    settle(vcx);
    vcx.simulate_keystrokes(&["alt-up"; 14].join(" "));
    arrive(vcx, 136);
    state.update(vcx, |s, cx| s.truncate_subagent_stack(0, cx));
    settle(vcx);
    let at = point_at(vcx, 100);
    vcx.simulate_click(at, Modifiers::default());
    arrive(vcx, 100);

    state.update(vcx, |s, cx| {
        s.transcript_display.show_chat_outline = false;
        cx.notify();
    });
    settle(vcx);
    assert!(vcx.debug_bounds("message-marks-primary").is_none());
}

fn asks(id: &str, category: ToolCategory, summary: &str) -> ItemContent {
    ItemContent::PermissionRequest {
        request_id: SageServerRequestId::parse(id).unwrap(),
        category,
        label: words("Request"),
        summary: words(summary),
        source: PermissionRequestSource::Harness,
        reason: None,
        state: ServerRequestState::Asked,
        offered_option_kinds: Some(
            BoundedVec::new(
                "options",
                vec![
                    PermissionOptionKind::AllowOnce,
                    PermissionOptionKind::RejectOnce,
                ],
            )
            .unwrap(),
        ),
        always_allow_scopes: BoundedVec::default(),
        accepts_deny_reason: true,
        user_input: None,
        answers: None,
        is_plan_approval: false,
        user_deny_note: None,
    }
}

#[gpui::test]
fn a_command_that_cannot_be_shown_is_denied_unless_the_user_chooses(cx: &mut TestAppContext) {
    let long = format!("{}[redacted]", "Write-Output one\n".repeat(20));
    for (summary, is_long) in [
        (
            "command hidden: contains content Sage will not display; review before approving",
            false,
        ),
        (&*long, true),
    ] {
        let (_folder, rt, mut page) = empty_chat();
        let request = vec![(None, asks("request", ToolCategory::Execute, summary))];
        let asking = turn(&page, 1, TurnState::Running, request);
        page.turns = BoundedVec::new("turns", vec![asking]).unwrap();
        let (state, vcx) = show_chat(cx, rt, page);
        for (part, shown) in [
            ("perm-opt-deny-selected", true),
            ("perm-hidden-deny-warning", true),
            ("perm-opt-allow-idle", !is_long),
        ] {
            assert_eq!(vcx.debug_bounds(part).is_some(), shown, "{part}: {summary}");
        }
        if is_long {
            vcx.executor().advance_clock(Duration::from_millis(400));
            click(vcx, "perm-opt-show-all-idle");
            assert!(vcx.debug_bounds("perm-opt-allow-idle").is_some());
            assert!(vcx.debug_bounds("perm-opt-deny-selected").is_some());
        }
        click(vcx, "perm-writein-idle");
        vcx.simulate_input("use rg instead");
        settle(vcx);
        assert!(vcx.debug_bounds("perm-opt-deny-idle").is_some());
        vcx.simulate_keystrokes("enter");
        settle(vcx);
        state.read_with(vcx, |s, _| {
            let mut toasts = s.toasts.iter();
            assert!(toasts.any(|t| t.message.starts_with("Your answer wasn't sent")));
        });
    }
}

#[gpui::test]
fn a_chat_says_when_the_agent_stopped_without_a_word_after_deny(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let request = |answer| {
        let mut request = asks("request", ToolCategory::Execute, "Run a command");
        if let ItemContent::PermissionRequest { state, .. } = &mut request {
            *state = answer;
        }
        (None, request)
    };
    let says = |role, text: &str| {
        let text = words(text);
        (
            None,
            ItemContent::Text {
                role,
                text,
                phase: None,
            },
        )
    };
    let thought = || {
        let thought = ItemContent::ThoughtSummary {
            summary: words("The user said no"),
            duration_ms: None,
            estimated_tokens: None,
        };
        (None, thought)
    };
    let denied = || request(ServerRequestState::ResolvedDeclined);
    let answer = || says(TextRole::Assistant, "I could not run it.");
    let cases = [
        (true, TurnState::Completed, vec![denied()]),
        (
            true,
            TurnState::Completed,
            vec![answer(), denied(), thought()],
        ),
        (false, TurnState::Completed, vec![denied(), answer()]),
        (
            false,
            TurnState::Completed,
            vec![denied(), request(ServerRequestState::ResolvedAllowed)],
        ),
        (false, TurnState::Cancelled, vec![denied()]),
        (false, TurnState::Running, vec![denied()]),
    ];
    let turns = cases.map(|(shown, state, items)| (shown, turn(&page, 1, state, items)));
    page.turns = BoundedVec::new("turns", vec![turns[0].1.clone()]).unwrap();
    let (state, vcx) = show_chat(cx, rt, page);
    for (nth, (shown, turn)) in turns.into_iter().enumerate() {
        update_turns(&state, vcx, vec![turn]);
        assert_eq!(
            vcx.debug_bounds("ended-after-denial").is_some(),
            shown,
            "case {nth}"
        );
    }
}

#[gpui::test]
fn only_a_plan_is_reviewed_as_a_plan_and_only_the_users_words_are_shown_as_theirs(
    cx: &mut TestAppContext,
) {
    let (_folder, rt, mut page) = empty_chat();
    let plan = ItemContent::ToolCall {
        presentation: ToolPresentation::SwitchMode {
            label: words("Ready to code?"),
            mode_id: None,
            mode_label: None,
            plan_markdown: Some(words("# Plan\n- Step A")),
        },
        input_summary: None,
        output_summary: None,
    };
    let review = |closed: Option<(ServerRequestState, Option<&str>)>| {
        let mut request = asks("plan", ToolCategory::SwitchMode, "# Plan\n- Step A");
        if let ItemContent::PermissionRequest {
            state,
            reason,
            user_deny_note,
            is_plan_approval,
            ..
        } = &mut request
        {
            *is_plan_approval = true;
            if let Some((closed, note)) = closed {
                *state = closed;
                *reason = Some(words("Blocked path: harness text"));
                *user_deny_note = note.map(words);
            }
        }
        request
    };
    let leave = asks("leave", ToolCategory::SwitchMode, "Leave the worktree");
    let declined = ServerRequestState::ResolvedDeclined;
    let running = |page: &AcpChatPage, requests: Vec<ItemContent>| {
        let requests = requests.into_iter().map(|request| (None, request));
        let contents = [(Some(ToolState::Completed), plan.clone())];
        let contents = contents.into_iter().chain(requests).collect();
        vec![turn(page, 1, TurnState::Running, contents)]
    };
    page.turns = BoundedVec::new("turns", running(&page, vec![review(None)])).unwrap();
    let (state, vcx) = show_chat(cx, rt, page.clone());
    let parts = [
        "perm-card-plan",
        "perm-card-generic",
        "transcript-plan-card-switch-primary-item-1-0",
        "plan-user-note-item-1-0",
        "plan-user-note-item-1-3",
    ];
    let shown = |vcx: &mut VisualTestContext| parts.map(|part| vcx.debug_bounds(part).is_some());
    assert_eq!(shown(vcx), [true, false, false, false, false]);

    let refused = review(Some((declined, None)));
    update_turns(&state, vcx, running(&page, vec![refused, leave.clone()]));
    assert_eq!(shown(vcx), [false, true, true, false, false]);

    let refused = review(Some((declined, Some("use rg instead"))));
    update_turns(
        &state,
        vcx,
        running(&page, vec![refused, leave, plan.clone()]),
    );
    let revised = "transcript-plan-card-switch-primary-item-1-3";
    assert!(vcx.debug_bounds(revised).is_some());
    assert_eq!(shown(vcx), [false, true, true, true, false]);
}

const REWINDS_EVERYTHING: RewindCapability = RewindCapability {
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
    fork_rebind: false,
};

#[test]
fn fork_and_rewind_are_offered_only_where_they_can_work() {
    let latest = TurnActionInput {
        rewind: REWINDS_EVERYTHING,
        turn_has_target: true,
        next_turn_has_target: true,
        turn_in_current_session: true,
        turn_state: TurnState::Completed,
        turn_is_latest: true,
        turn_has_file_changes: true,
        turn_has_command_changes: false,
        turn_has_file_checkpoint: false,
        session_is_hot: true,
        session_can_resume: true,
        harness_available: true,
        parent_chat_exists: true,
        in_flight: false,
        chat_running: false,
        read_only: false,
        turns_removed: 1,
    };
    type Change = fn(&mut TurnActionInput);
    let cases: [(&str, Change, [bool; 4]); 12] = [
        ("the latest answer", |_| {}, [true, true, true, true]),
        (
            "an older answer",
            |turn| turn.turn_is_latest = false,
            [true, true, true, false],
        ),
        (
            "an older answer without a next one to cut at",
            |turn| {
                turn.turn_is_latest = false;
                turn.next_turn_has_target = false;
            },
            [false, true, true, false],
        ),
        (
            "an answer without changed files",
            |turn| turn.turn_has_file_changes = false,
            [true, true, false, true],
        ),
        (
            "a session closed by an earlier undo",
            |turn| turn.session_is_hot = false,
            [true, true, true, true],
        ),
        (
            "a session that cannot come back",
            |turn| {
                turn.session_is_hot = false;
                turn.session_can_resume = false;
            },
            [false, true, false, true],
        ),
        (
            "an answer whose files were changed by a command",
            |turn| {
                turn.turn_has_file_changes = false;
                turn.turn_has_command_changes = true;
            },
            [true, true, false, true],
        ),
        (
            "an agent that cannot preview files",
            |turn| turn.rewind.effects.file_preview = false,
            [true, true, false, true],
        ),
        (
            "an answer of the parent chat",
            |turn| turn.turn_in_current_session = false,
            [true, false, false, false],
        ),
        (
            "an answer of a deleted parent chat",
            |turn| {
                turn.turn_in_current_session = false;
                turn.parent_chat_exists = false;
            },
            [false, false, false, false],
        ),
        (
            "an answer that was cut off",
            |turn| turn.turn_state = TurnState::Cancelled,
            [false, true, true, true],
        ),
        (
            "an agent that is not installed",
            |turn| turn.harness_available = false,
            [false, true, true, true],
        ),
    ];
    for (name, change, offered) in cases {
        let mut input = latest;
        change(&mut input);
        let actions = resolve_turn_message_actions(input);
        assert_eq!(
            [
                actions.can_fork,
                actions.can_rewind_conversation,
                actions.can_rewind_files,
                actions.retry_uses_rewind,
            ],
            offered,
            "{name}"
        );
        let has_changes = input.turn_has_file_changes || input.turn_has_command_changes;
        assert!(
            actions.can_rewind_files
                || actions.files_stay_changed
                || !has_changes
                || !input.turn_in_current_session,
            "{name}"
        );
    }
    let unsupported = resolve_turn_message_actions(TurnActionInput {
        rewind: RewindCapability::latest_fork(false),
        ..latest
    });
    let expected = TurnMessageActions {
        fork_disabled_reason: Some("This agent does not support forking conversations."),
        ..TurnMessageActions::default()
    };
    assert_eq!(unsupported, expected);
}

#[gpui::test]
fn rewind_asks_what_to_restore_and_an_agent_without_fork_does_nothing(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    add_finished_turns(&rt, &page, 1, "user");
    let edit = ItemContent::ToolCall {
        presentation: ToolPresentation::Edit {
            label: words("Edit src/lib.rs"),
            resources: BoundedVec::default(),
            additions: Some(2),
            deletions: Some(1),
            preview_hunk: None,
        },
        input_summary: None,
        output_summary: None,
    };
    let answered = turn(
        &page,
        1,
        TurnState::Completed,
        vec![
            (
                None,
                ItemContent::UserPrompt {
                    text: words("Hello"),
                },
            ),
            (Some(ToolState::Completed), edit),
            (None, says(TextRole::Assistant, "Hi there")),
        ],
    );
    let session = |rewind| {
        let mut capabilities: CapabilitySnapshotV1 =
            serde_json::from_str(PENDING_CAPABILITIES_JSON).unwrap();
        capabilities.resume_session = true;
        capabilities.rewind = rewind;
        let session = SessionProjection {
            id: answered.session_id.clone(),
            ordinal: 1,
            binding_id: BindingId::new("binding", "claude-code-sdk").unwrap(),
            model_id: None,
            state: SessionState::Ready,
            residency: Residency::Hot,
            runtime_epoch: Some(RuntimeEpoch::new(1).unwrap()),
            next_runtime_epoch: None,
            capabilities,
            permission_requests: true,
            revision: EntityRevision::ZERO,
            projection_revision: ProjectionRevision::ZERO,
            legacy: false,
            resumes_session_id: None,
        };
        BoundedVec::new("sessions", vec![session]).unwrap()
    };
    page.current_session_id = Some(answered.session_id.clone());
    page.sessions = session(REWINDS_EVERYTHING);
    page.turns = BoundedVec::new("turns", vec![answered.clone()]).unwrap();
    let later = (2..=20).map(|at| turn(&page, at, TurnState::Completed, Vec::new()));
    let turns = later.rev().chain([answered.clone()]).collect();
    let chat = page.chat_id.as_str().to_owned();
    let (state, vcx) = show_chat(cx, rt, page);
    vcx.update(|_, cx| sage_gpui_shell::shell::register_keybindings(cx));
    state.update(vcx, |s, cx| {
        s.harnesses = vec![agent("claude-code-sdk", "Claude Code", &[])];
        cx.notify();
    });
    settle(vcx);
    let choices = [
        "rewind-choice-conv-primary-turn-1",
        "rewind-choice-files-primary-turn-1",
    ];
    click(vcx, "rewind-u-primary-turn-1");
    assert!(
        choices
            .iter()
            .all(|choice| vcx.debug_bounds(choice).is_some())
    );
    update_turns(&state, vcx, turns);
    for width in [360.0, 720.0] {
        vcx.simulate_resize(gpui::size(px(width), px(760.0)));
        settle(vcx);
        let shown = vcx.debug_bounds("chat-pane-primary").unwrap();
        for part in ["rewind-menu-primary-turn-1", choices[0], choices[1]] {
            let part = vcx.debug_bounds(part).unwrap();
            assert!(
                shown.contains(&part.origin) && shown.contains(&part.bottom_right()),
                "{width}: {part:?} in {shown:?}"
            );
        }
    }
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(
        choices
            .iter()
            .all(|choice| vcx.debug_bounds(choice).is_none())
    );

    let toast = |vcx: &mut VisualTestContext| {
        settle(vcx);
        state.update(vcx, |s, _| s.toasts.pop().unwrap().message)
    };
    let outcomes = choices.map(|choice| {
        click(vcx, "rewind-u-primary-turn-1");
        click(vcx, choice);
        toast(vcx)
    });
    let expected = [false, true].map(|restores_files| {
        state.update(vcx, |s, cx| {
            let (session, turn) = (answered.session_id.as_str(), answered.id.as_str());
            s.rewind_chat_to_turn(
                chat.clone(),
                session.into(),
                turn.into(),
                restores_files,
                None,
                cx,
            );
        });
        toast(vcx)
    });
    assert_eq!(outcomes, expected);
    assert_ne!(outcomes[0], outcomes[1]);

    state.update(vcx, |s, _| {
        let page = std::sync::Arc::make_mut(&mut s.chat_pages.get_mut(&chat).unwrap().page);
        page.sessions = session(RewindCapability::latest_fork(false));
    });
    update_turns(&state, vcx, vec![answered.clone()]);
    assert!(vcx.debug_bounds("rewind-u-primary-turn-1").is_none());
    let shown = |s: &WorkbenchState, _: &gpui::App| (s.chat_pages.len(), s.active_chat_id.clone());
    let before = state.read_with(vcx, shown);
    click(vcx, "fork-a-primary-turn-1");
    assert_eq!(state.read_with(vcx, shown), before);
}

#[gpui::test]
fn every_picture_of_a_chat_with_many_pictures_is_shown(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let page = saved.runtime.load_chat_page(&saved.project.id, &saved.chat);
    let page = page.unwrap();
    let root = SageRootId::parse(saved.project.roots[0].id.clone()).unwrap();
    let looks_at_pictures = |ordinal: u64| {
        let pictures = (0..13).map(|at| {
            let name = format!("picture-{ordinal}-{at}.png");
            std::fs::write(saved.folder.join("repo").join(&name), &name).unwrap();
            let resource = SafeResourceRef::new(root.clone(), name).unwrap();
            SafeResourceLocation::Resource { resource }
        });
        let look = ItemContent::ToolCall {
            presentation: ToolPresentation::ImageView {
                label: words("Viewed pictures"),
                resources: BoundedVec::new("resources", pictures.collect()).unwrap(),
            },
            input_summary: None,
            output_summary: None,
        };
        let done = Some(ToolState::Completed);
        turn(&page, ordinal, TurnState::Completed, vec![(done, look)])
    };
    let mut page = page.clone();
    page.turns = BoundedVec::new("turns", (1..5).map(looks_at_pictures).collect()).unwrap();
    let (state, vcx) = show_chat(cx, saved.runtime, page);
    wait_while("the pictures of the last turn are shown", || {
        settle(vcx);
        click(vcx, "img-thumb-primary-turn-4-0");
        state.update(vcx, |s, _| {
            let shown = s.lightbox.take().unwrap().images;
            shown.len() != 13 || shown.iter().any(|picture| picture.decoded.is_none())
        })
    });
}

struct FakeCodex {
    base: TestTempDir,
    codex_bin: PathBuf,
}

impl FakeCodex {
    fn install() -> Self {
        let base = TestTempDir::new("sage-fake-codex");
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
  }} else if (msg.method === 'thread/start' && mode === 'signed_out') {{
    send({{ id: msg.id, error: {{ code: -32000, message: 'authentication required: sign-in required' }} }});
  }} else if (msg.method === 'thread/start') {{
    if (mode === 'one_writer') fs.writeFileSync(writerPath('thr-parent'), String(process.pid));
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
      if (mode === 'busy_until_ok') {{
        const ends = setInterval(() => {{
          if (fs.readFileSync(modePath, 'utf8').trim() !== 'ok') return;
          clearInterval(ends);
          send({{ method: 'turn/completed', params: {{ threadId: tid, turn: {{ id: turnId, status: 'completed' }} }} }});
        }}, 20);
      }}
      return;
    }}
    const command = {{ id: 'ping', type: 'commandExecution', command: 'ping', status: 'inProgress', processId: '7' }};
    if (mode === 'asks') {{
      const asked = {{ threadId: tid, turnId, itemId: 'ls' }};
      send({{ method: 'item/started', params: {{ threadId: tid, turnId, item: {{ id: 'ls', type: 'commandExecution', command: 'ls', status: 'inProgress' }} }} }});
      send({{ id: 900, method: 'item/commandExecution/requestApproval', params: {{ ...asked, command: 'ls', cwd: process.cwd() }} }});
      return;
    }}
    if (mode === 'asks_while_working' || mode === 'asks_and_ends') {{
      const questions = [{{ title: 'Which database?', options: ['Postgres', 'SQLite'] }}];
      const item = {{ id: 'ask', type: 'agentMessage', text: 'Which database?', phase: 'final_answer', delivery: 'async', questions }};
      for (const method of ['item/started', 'item/completed']) send({{ method, params: {{ threadId: tid, turnId, item }} }});
      if (mode === 'asks_and_ends') send({{ method: 'turn/completed', params: {{ threadId: tid, turn: {{ id: turnId, status: 'completed' }} }} }});
      return;
    }}
    if (mode === 'asks_and_takes_back') {{
      const questions = [{{ id: 'db', header: 'Database', question: 'Which one?', options: null }}];
      send({{ id: 902, method: 'item/tool/requestUserInput', params: {{ threadId: tid, turnId, itemId: 'ask', questions }} }});
      send({{ method: 'serverRequest/resolved', params: {{ threadId: tid, requestId: 902 }} }});
      send({{ method: 'turn/completed', params: {{ threadId: tid, turn: {{ id: turnId, status: 'completed' }} }} }});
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

    fn set_mode(&self, mode: &str) {
        std::fs::write(self.base.join("mode.txt"), mode).unwrap();
    }

    fn set_version(&self, from: &str, to: &str) {
        let program = (self.base).join("bin/node_modules/@openai/codex/bin/codex.js");
        let script = std::fs::read_to_string(&program).unwrap();
        std::fs::write(program, script.replace(from, to)).unwrap();
    }

    fn rpc_log(&self) -> String {
        std::fs::read_to_string(self.base.join("rpc.jsonl")).unwrap_or_default()
    }

    fn open_runtime(&self) -> OpenRuntime {
        self.open_runtime_in("profile")
    }

    fn open_runtime_in(&self, profile: &str) -> OpenRuntime {
        let deadline = Instant::now() + Duration::from_secs(5);
        let rt = loop {
            match BackendRuntime::open_in(self.base.join(profile)) {
                Ok(rt) => break OpenRuntime(rt),
                Err(error) => assert!(Instant::now() < deadline, "{error:?}"),
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let mut events = rt.subscribe_runtime_events();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline
            && !matches!(
                events.try_recv(),
                Ok(RuntimeEvent::Host(env))
                    if matches!(env.event, HostEvent::HarnessRefreshFinished { .. })
            )
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.choose_config_dir(&rt, "codex-home");
        rt
    }

    fn choose_config_dir(&self, rt: &BackendRuntime, name: &str) {
        let folder = self.base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let (program, folder) = (self.codex_bin.to_str(), folder.to_str());
        let saved = rt.settings().set_harness_override("codex", program, folder);
        saved.unwrap();
        rt.rediscover_harnesses_blocking();
    }

    fn chat_with_one_turn(&self, rt: &BackendRuntime) -> (String, String) {
        self.chat_with_one_turn_in(rt, "repo")
    }

    fn chat_with_one_turn_in(&self, rt: &BackendRuntime, repo: &str) -> (String, String) {
        let repo = self.base.join(repo);
        std::fs::create_dir_all(&repo).unwrap();
        let project = rt.create_project(&repo).unwrap().project.unwrap().id;
        let chat = rt.create_chat(&project).unwrap();
        send(rt, &project, &chat, "first");
        self.wait_turn_complete(rt, &project, &chat, 1);
        (project, chat)
    }

    fn chat_that_is_asked(&self, rt: &BackendRuntime, mode: &str) -> (String, String) {
        let (project, chat) = self.chat_with_one_turn(rt);
        self.set_mode(mode);
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "list the files");
        prompt.access_mode = M::Ask;
        rt.send_prompt_async(prompt, Box::new(|| ()));
        wait_while("the agent got it", || {
            rt.open_requests().unwrap().is_empty()
        });
        (project, chat)
    }

    fn half_answered(
        &self,
        rt: &BackendRuntime,
        project: &str,
        chat: &str,
        prompt: SendPromptRequest,
    ) -> AcpChatPage {
        self.set_mode("busy");
        rt.send_prompt_async(prompt, Box::new(|| ()));
        wait_while("the answer started", || {
            let turn = latest_turn(rt, project, chat);
            turn.state.is_terminal() || turn.items.as_slice().len() != 2
        });
        rt.load_chat_page(project, chat).unwrap()
    }

    fn stop_agent(&self, rt: &BackendRuntime, project: &str, chat: &str) {
        self.set_mode("stopped");
        wait_while("the stopped agent was released", || {
            current_session(rt, project, chat).residency != Residency::Cold
        });
    }

    fn start_unfinished_turn(&self, rt: &BackendRuntime, project: &str, chat: &str) {
        self.set_mode("busy");
        send(rt, project, chat, "interrupted");
        wait_while("the second turn started", || {
            current_session(rt, project, chat).state != SessionState::Active
                || self.count_rpc("turn/start") < 2
        });
    }

    fn send_during_the_turn(&self, rt: &BackendRuntime, project: &str, chat: &str, text: &str) {
        let items = || latest_turn(rt, project, chat);
        wait_while("the answer started", || items().items.as_slice().len() < 2);
        let turn = items();
        rt.steer_turn_async(
            sage_gpui_core::runtime::SteerTurnRequest {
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
        wait_while("the message was accepted", || {
            items().items.as_slice().len() < 3
        });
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
    ) -> AcpChatPage {
        let mut rx = rt.subscribe_runtime_events();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            while let Ok(ev) = rx.try_recv() {
                if let RuntimeEvent::Host(env) = ev
                    && let HostEvent::SendFailed { chat_id, error, .. } = env.event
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
                    .filter(|t| t.state == TurnState::Completed)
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

struct OpenRuntime(BackendRuntime);

impl std::ops::Deref for OpenRuntime {
    type Target = BackendRuntime;

    fn deref(&self) -> &BackendRuntime {
        &self.0
    }
}

impl Drop for OpenRuntime {
    fn drop(&mut self) {
        self.0.shutdown_background_workers();
    }
}

fn wait_while(what: &str, mut is_waiting: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while is_waiting() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn settle_while(vcx: &mut VisualTestContext, what: &str, is_waiting: impl Fn() -> bool) {
    wait_while(what, || {
        settle(vcx);
        is_waiting()
    });
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let at = vcx.debug_bounds(selector).expect(selector).center();
    vcx.simulate_click(at, Modifiers::default());
    settle(vcx);
}

fn show_chat(
    cx: &mut TestAppContext,
    rt: BackendRuntime,
    page: AcpChatPage,
) -> (Entity<WorkbenchState>, &mut VisualTestContext) {
    let chat = page.chat_id.as_str().to_owned();
    let turns = page.turns.as_slice().to_vec();
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_chat_id = Some(chat.clone());
        s.sidebar_collapsed = true;
        s.overview_open = false;
        s.chat_pages.insert(chat, loaded(page, turns));
        s
    });
    let shown = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| {
        let view = cx.new(|cx| WorkbenchView::new(shown, w, cx));
        gpui_component::Root::new(view, w, cx)
    });
    settle(vcx);
    (state, vcx)
}

fn current_session(rt: &BackendRuntime, project: &str, chat: &str) -> SessionProjection {
    let page = rt.load_chat_page(project, chat).unwrap();
    let mut sessions = page.sessions.as_slice().iter();
    let current = sessions.find(|session| Some(&session.id) == page.current_session_id.as_ref());
    current.unwrap().clone()
}

fn latest_turn(rt: &BackendRuntime, project: &str, chat: &str) -> TurnProjection {
    let page = rt.load_chat_page(project, chat).unwrap();
    page.turns.as_slice()[0].clone()
}

fn send_error(events: &mut tokio::sync::broadcast::Receiver<RuntimeEvent>) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "the send did not fail");
        match events.try_recv() {
            Ok(RuntimeEvent::Host(env)) => {
                if let HostEvent::SendFailed { error, .. } = env.event {
                    break error;
                }
            }
            Ok(RuntimeEvent::Local(BackendEvent::SendFailed { error, .. })) => break error,
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn codex_prompt(project: &str, chat: &str, effort: Option<&str>, text: &str) -> SendPromptRequest {
    SendPromptRequest {
        project_id: project.into(),
        chat_id: chat.into(),
        binding_id: "codex-app-server".into(),
        model_id: Some("gpt-5.4".into()),
        effort: effort.map(Into::into),
        access_mode: M::WorkspaceWrite,
        prompt_text: text.into(),
        images: Vec::new(),
    }
}

fn send(rt: &BackendRuntime, project: &str, chat: &str, text: &str) {
    let prompt = codex_prompt(project, chat, Some("high"), text);
    rt.send_prompt_async(prompt, Box::new(|| ()));
}

fn stop_turn(rt: &BackendRuntime, project: &str, chat: &str) {
    let turn = latest_turn(rt, project, chat);
    rt.cancel_turn_async(
        project.into(),
        chat.into(),
        turn.session_id.as_str().into(),
        turn.id.as_str().into(),
        "codex-app-server".into(),
    );
}

#[gpui::test]
fn a_chat_started_without_a_model_shows_and_keeps_the_one_the_agent_runs(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    codex.set_mode("own_model");
    let (project, chat) = {
        let rt = codex.open_runtime();
        let repo = rt.create_project(&codex.base.join("repo")).unwrap();
        let project = repo.project.unwrap().id;
        let chat = rt.create_chat(&project).unwrap();
        (project, chat)
    };
    let mut shown = Vec::new();
    for turns in 1..=2 {
        let rt = codex.open_runtime();
        rt.switch_project(&project).unwrap();
        let state = cx.new(|_| WorkbenchState::new(rt.clone()));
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
                    sage_gpui_core::state::ChatComposerSelection {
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
}

#[gpui::test]
fn a_note_about_an_agent_shows_only_while_it_is_true_for_the_selected_one(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let chat = page.chat_id.as_str().to_owned();
    let said = vec![(None, says(TextRole::User, "add a file"))];
    page.turns =
        BoundedVec::new("turns", vec![turn(&page, 1, TurnState::Completed, said)]).unwrap();
    let (state, vcx) = show_chat(cx, rt, page);
    let refuses = [M::ReadOnly, M::WorkspaceWrite, M::FullAccess].map(|id| AccessModeCapability {
        id,
        label: String::new(),
        description: if id == M::WorkspaceWrite {
            sage_acp_core::CODEX_REFUSES_EDITS.into()
        } else {
            String::new()
        },
        session_mode_id: None,
        fallback: false,
    });
    let restarted = |agent| {
        format!(
            "{agent} started a new conversation in this chat and does not remember the messages before it."
        )
    };
    let refused = sage_acp_core::CODEX_REFUSES_EDITS_START.to_owned();
    let limit = |resets_at| {
        Some(UsageLimitNotice {
            provider: RequiredText::new("provider", "Codex").unwrap(),
            label: None,
            used_percent: Some(90),
            window_minutes: Some(300),
            resets_at: Some(resets_at),
        })
    };
    let near_limit = || "You're close to a Codex usage limit.".to_owned();
    for (text, mode, plans, usage_limit, shown) in [
        (refused.clone(), M::WorkspaceWrite, false, None, true),
        (refused.clone(), M::FullAccess, false, None, false),
        (refused, M::WorkspaceWrite, true, None, false),
        (restarted("Codex"), M::FullAccess, false, None, true),
        (restarted("Claude Code"), M::FullAccess, false, None, false),
        (near_limit(), M::FullAccess, false, limit(1), false),
        (
            near_limit(),
            M::FullAccess,
            false,
            limit(253_402_300_799),
            true,
        ),
    ] {
        state.update(vcx, |s, cx| {
            let mut codex = agent("codex-app-server", "Codex", &refuses);
            codex.id = "codex".into();
            s.harnesses = vec![codex];
            s.composer_plan_modes.insert(chat.clone(), plans);
            s.select_access_mode_for_chat(&chat, Some(mode), cx);
            let page = std::sync::Arc::make_mut(&mut s.chat_pages.get_mut(&chat).unwrap().page);
            page.session_notices = vec![SessionNotice {
                identity: None,
                level: SessionNoticeLevel::Warning,
                diagnostic: false,
                text: RequiredText::new("notice", &text).unwrap(),
                source: None,
                usage_limit,
            }];
            cx.notify();
        });
        settle(vcx);
        let strip = vcx.debug_bounds("session-notices-strip");
        assert_eq!(strip.is_some(), shown, "{mode:?} {plans}: {text}");
    }
}

#[gpui::test]
fn keys_and_selected_text_survive_scrolling_far_away_in_a_long_chat(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let answer = "A sentence of a long answer. ".repeat(60);
    let answers = (1..=20).rev().map(|ordinal| {
        let said = vec![(None, says(TextRole::Assistant, &answer))];
        turn(&page, ordinal, TurnState::Completed, said)
    });
    page.turns = BoundedVec::new("turns", answers.collect()).unwrap();
    let (_state, vcx) = show_chat(cx, rt, page);
    let rest = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_millis(600));
        settle(vcx);
    };
    rest(vcx);
    let below = vcx.debug_bounds("turn-row-turn-19").unwrap();
    let at = below.bottom_center() - point(px(0.0), px(80.0));
    vcx.simulate_click(at, Modifiers::none());
    for press in 1..=5 {
        let before = vcx.debug_bounds("turn-row-turn-20").unwrap().top();
        vcx.simulate_keystrokes("pageup");
        rest(vcx);
        let after = vcx.debug_bounds("turn-row-turn-20").unwrap().top();
        assert!(after > before + px(100.0), "Page Up {press} must scroll");
    }
    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let selected = |vcx: &VisualTestContext| {
        vcx.read(|cx| ActiveSelectionScope::selected_text_in_scope(scope, cx).0)
    };
    let shown = vcx.read(|cx| RenderedFindRegistry::views_for_item(scope, "item-14-0", cx));
    shown[0].1.update(vcx, |view, cx| view.select_all(cx));
    let all = selected(vcx);
    assert!(!all.is_empty());
    vcx.simulate_keystrokes("end");
    rest(vcx);
    assert_eq!(selected(vcx), all);
}

#[gpui::test]
fn a_long_answer_draws_only_what_is_near_and_still_reads_and_copies_as_one(
    cx: &mut TestAppContext,
) {
    let (_folder, rt, mut page) = empty_chat();
    let section = |nth| {
        let code = "```rust\nlet a = 1;\n\n[b]: x\nlet b = 2;\n```";
        let words = format!("[x] {}", "Some words about it. ".repeat(12));
        format!("## Section {nth}\n\n{words}\n\n- one\n- two\n\n### Code\n\n{code}\n\n{words}\n\n")
    };
    let sections: String = (1..=40).map(section).collect();
    let answer = |ordinal, first_line: &str| {
        let text = format!("{first_line}\n\n{sections}");
        let said = vec![(None, says(TextRole::Assistant, &text))];
        turn(&page, ordinal, TurnState::Completed, said)
    };
    let drawn_as_one = answer(1, "[x]: https://example.com\n\n(x)");
    let answers = vec![answer(2, "(x)"), drawn_as_one];
    page.turns = BoundedVec::new("turns", answers).unwrap();
    let (state, vcx) = show_chat(cx, rt, page);
    let scope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let height = |vcx: &mut VisualTestContext, answer| {
        f32::from(vcx.debug_bounds(answer).unwrap().size.height)
    };
    let parts = vcx.read(|cx| RenderedFindRegistry::views_for_item(scope, "item-2-0", cx));
    let whole = vcx.read(|cx| RenderedFindRegistry::views_for_item(scope, "item-1-0", cx));
    assert!(parts.len() > 10 && whole.len() == 1, "{}", parts.len());
    let (in_parts, as_one) = ("md-primary-item-2-0", "md-primary-item-1-0");
    let heights = [in_parts, as_one].map(|answer| height(vcx, answer));
    assert!((heights[0] - heights[1]).abs() < 2.0, "{heights:?}");

    let first_top = |vcx: &VisualTestContext| vcx.read(|cx| parts[0].1.read(cx).bounds().top());
    let answer_top = |vcx: &mut VisualTestContext| vcx.debug_bounds(in_parts).unwrap().top();
    let (left_at, was_at) = (first_top(vcx), answer_top(vcx));
    for _ in 0..4 {
        wheel(vcx, 100.0);
        settle(vcx);
    }
    assert!(answer_top(vcx) > was_at + px(300.0));
    assert_eq!(first_top(vcx), left_at, "the first part is far away");
    assert_eq!(height(vcx, in_parts), heights[0]);

    let chat = vcx.debug_bounds("chat-scope-primary").unwrap().center();
    vcx.simulate_click(chat, Modifiers::none());
    settle(vcx);
    vcx.simulate_keystrokes("ctrl-a");
    settle(vcx);
    vcx.simulate_keystrokes("ctrl-c");
    let copied = vcx.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap());
    let headings = copied.matches("Section ").count();
    assert_eq!((headings, copied.matches("let b = 2;").count()), (40, 40));
    assert!(copied.starts_with("(x)"));

    let bounds =
        |vcx: &VisualTestContext, part: usize| vcx.read(|cx| parts[part].1.read(cx).bounds());
    let near = (0..20).find_map(|_| {
        wheel(vcx, 100.0);
        settle(vcx);
        (1..parts.len()).find(|part| (bounds(vcx, *part).top() - chat.y).abs() < px(100.0))
    });
    let part = near.unwrap();
    let from = bounds(vcx, part - 1).bottom_left() + point(px(60.0), px(-8.0));
    let to = bounds(vcx, part).origin + point(px(200.0), px(60.0));
    let held = gpui::MouseButton::Left;
    vcx.simulate_mouse_down(from, held, Modifiers::none());
    vcx.simulate_mouse_move(to, Some(held), Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(to, held, Modifiers::none());
    settle(vcx);
    let selected = vcx.read(ActiveSelectionScope::last_capture).unwrap();
    let block = selected.source_item_id.clone();
    state.update(vcx, |state, cx| {
        let cited = ComposerCitationMeta {
            source: CitationSource::Transcript,
            quote: selected.selected_text.clone(),
            comment: None,
            source_label: None,
            message_id: block,
            artifact_id: None,
            occurrence: 0,
            anchor_pos: None,
            anchor_scroll_y: None,
        };
        state.upsert_citation_chip("cited", cited, cx).unwrap();
    });
    let marked = vcx.read(|cx| {
        let on_click = std::sync::Arc::new(|_: &str, _: &mut _, _: &mut _| {});
        let marks = ScopedAnnotationMarks::for_transcript(state.read(cx), "cited", None, on_click);
        let marks = marks.unwrap();
        let marked_in = |(ix, view): &(usize, Entity<TextViewState>)| {
            let marks = marks.for_block("item-2-0", *ix)?;
            let text = view.read(cx).rendered_text();
            let ranges = mark_ranges(text.as_str(), Some(&text), &marks.marks, &[]);
            Some(text.as_str()[ranges[0].clone()].to_owned())
        };
        parts.iter().filter_map(marked_in).collect::<Vec<_>>()
    });
    assert_eq!(marked.len(), 2);
    assert_eq!(marked.join("\n"), selected.selected_text);
}

#[gpui::test]
fn the_first_drag_in_the_other_chat_of_a_split_selects_its_text(cx: &mut TestAppContext) {
    let (_folder, rt, page) = empty_chat();
    let project = page.project_id.as_str().to_owned();
    let first = page.chat_id.as_str().to_owned();
    let second = rt.create_chat(&project).unwrap();
    let other = rt.load_chat_page(&project, &second).unwrap();
    let answered = |page: &AcpChatPage, ordinal| {
        let said = says(TextRole::Assistant, "Made both files.");
        turn(page, ordinal, TurnState::Completed, vec![(None, said)])
    };
    let shown = loaded(
        other.clone(),
        vec![answered(&other, 2), answered(&other, 1)],
    );
    let mut page = page;
    page.turns = BoundedVec::new("turns", vec![answered(&page, 1)]).unwrap();
    let (state, vcx) = show_chat(cx, rt, page);
    state.update(vcx, |state, cx| {
        state.chat_pages.insert(second.clone(), shown);
        state.split_chats = Some(AgentChatSplit {
            project_id: project,
            primary_chat_id: first,
            secondary_chat_id: second,
            split_percent: 50,
        });
        cx.notify();
    });
    settle(vcx);
    let scopes = [ChatScopeSlot::Primary, ChatScopeSlot::Secondary].map(SelectionScope::ChatPane);
    let selected = |vcx: &VisualTestContext| {
        let text = |scope| vcx.read(|cx| ActiveSelectionScope::selected_text_in_scope(scope, cx).0);
        scopes.map(text)
    };
    let drag = |vcx: &mut VisualTestContext, text: &'static str, above: f32| {
        let text = vcx.debug_bounds(text).unwrap().origin;
        let held = Some(gpui::MouseButton::Left);
        vcx.simulate_mouse_move(text + point(px(1.0), px(8.0)), None, Modifiers::none());
        settle(vcx);
        let before = selected(vcx);
        let from = text + point(px(1.0), px(8.0 - above));
        vcx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
        for x in [40.0, 250.0] {
            vcx.simulate_mouse_move(text + point(px(x), px(8.0)), held, Modifiers::none());
        }
        let to = text + point(px(250.0), px(8.0));
        vcx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
        settle(vcx);
        before
    };
    let (none, all) = (String::new(), "Made both files.".to_owned());
    drag(vcx, "md-primary-item-1-0", 0.0);
    assert_eq!(selected(vcx), [all.clone(), none.clone()]);
    let before = drag(vcx, "md-secondary-item-1-0", 0.0);
    assert_eq!(before, [all.clone(), none.clone()], "pointing keeps it");
    assert_eq!(selected(vcx), [none.clone(), all.clone()]);

    let text = vcx.debug_bounds("md-secondary-item-1-0").unwrap().top();
    let above = text + px(14.0) - vcx.debug_bounds("chat-scope-secondary").unwrap().top();
    let above = f32::from(above);
    drag(vcx, "md-primary-item-1-0", 0.0);
    drag(vcx, "md-secondary-item-1-0", above);
    assert_eq!(selected(vcx), [none.clone(), none.clone()], "never in both");
    click(vcx, "chat-scope-primary");
    drag(vcx, "md-secondary-item-1-0", above);
    assert_eq!(selected(vcx), [none, all], "from above the transcript");
}

#[gpui::test]
fn a_quick_drag_quotes_all_the_words_and_knows_which_ones_they_are(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let answer =
        "Made both files.\n\nMade **both** files.\n\n- **Made both** files.\n\nMade both files.";
    let said = vec![(None, says(TextRole::Assistant, answer))];
    let answered = turn(&page, 1, TurnState::Completed, said);
    page.turns = BoundedVec::new("turns", vec![answered]).unwrap();
    let chat = page.chat_id.as_str().to_owned();
    let (state, vcx) = show_chat(cx, rt, page);
    let text = vcx.debug_bounds("md-primary-item-1-0").unwrap();
    let mut quoted = Vec::new();
    for y in (4..f32::from(text.size.height) as i32).step_by(6) {
        let at = |x: f32| text.origin + point(px(x), px(y as f32));
        let held = Some(gpui::MouseButton::Left);
        vcx.simulate_mouse_down(at(1.0), gpui::MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_move(at(40.0), held, Modifiers::none());
        settle(vcx);
        let moved = gpui::MouseMoveEvent {
            position: at(400.0),
            pressed_button: held,
            ..Default::default()
        };
        let released = gpui::MouseUpEvent {
            position: at(400.0),
            click_count: 1,
            ..Default::default()
        };
        vcx.update(|window, cx| {
            window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
            window.dispatch_event(gpui::PlatformInput::MouseUp(released), cx);
        });
        settle(vcx);
        if let Some(capture) = vcx.read(ActiveSelectionScope::last_capture) {
            quoted.push((capture.selected_text, capture.occurrence));
        }
    }
    quoted.dedup();
    let places = [0, 2, 3, 1].map(|nth| ("Made both files.".to_owned(), Some(nth)));
    assert_eq!(quoted, places);

    let typed = |vcx: &mut VisualTestContext, text: &str| {
        settle(vcx);
        vcx.simulate_input(text);
        settle(vcx);
        state.read_with(vcx, |s, _| s.composer_drafts.get(&chat).cloned())
    };
    vcx.update(|_, cx| sage_gpui_shell::shell::register_keybindings(cx));
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.debug_bounds("chat-primary-sel-comment").is_none());
    assert_eq!(typed(vcx, "why").as_deref(), Some("why"));
    vcx.simulate_mouse_down(
        text.origin + point(px(1.0), px(4.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        text.origin + point(px(400.0), px(4.0)),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    settle(vcx);
    vcx.simulate_mouse_up(
        text.origin + point(px(400.0), px(4.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    settle(vcx);
    click(vcx, "chat-primary-sel-comment");
    vcx.simulate_input("a note");
    vcx.simulate_keystrokes("enter");
    assert_eq!(typed(vcx, " so").as_deref(), Some("why so"));
}

#[gpui::test]
fn a_message_you_read_stays_in_place_when_the_window_gets_narrower(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let answer = "A sentence of a long answer. ".repeat(60);
    let turns = (1..=20).rev().map(|ordinal| {
        let said = vec![
            (None, says(TextRole::User, &"A line\n".repeat(8))),
            (None, says(TextRole::Assistant, &answer)),
        ];
        turn(&page, ordinal, TurnState::Completed, said)
    });
    page.turns = BoundedVec::new("turns", turns.collect()).unwrap();
    let (_state, vcx) = show_chat(cx, rt, page);
    let rest = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_millis(600));
        settle(vcx);
    };
    rest(vcx);
    let position = vcx.debug_bounds("turn-row-turn-20").unwrap().center();
    let scroll_up = |vcx: &mut VisualTestContext, by| {
        vcx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), by)),
            ..Default::default()
        });
        rest(vcx);
    };
    let top_of = |vcx: &mut VisualTestContext| {
        let row = vcx.debug_bounds("turn-row-turn-15").unwrap();
        row.top()
    };
    scroll_up(vcx, px(1200.0));
    for _ in 0..3 {
        let left = px(10.0) - top_of(vcx);
        scroll_up(vcx, left);
    }
    let before = top_of(vcx);
    vcx.simulate_resize(gpui::size(px(560.0), px(520.0)));
    rest(vcx);
    let after = top_of(vcx);
    assert!((after - before).abs() < px(24.0), "{before} became {after}");
}

fn another_agent_answers(rt: &BackendRuntime, project: &str, chat: &str) -> String {
    let page = rt.load_chat_page(project, chat).unwrap();
    let digest = "a".repeat(64);
    let other = sage_acp_store::replace_session_head(
        rt.engine().database(),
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
    let connection = rt.engine().database().write_connection().unwrap();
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
        codex.chat_with_one_turn(&rt)
    };
    let rt = codex.open_runtime();
    let other = another_agent_answers(&rt, &project, &chat);
    let connection = rt.engine().database().write_connection().unwrap();
    let question = sage_gpui_core::state::compose_prompt(
        "When does the harbour open?",
        &[sage_gpui_core::state::ComposerAttachment {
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
                rt.engine().database(),
                &sage_acp_store::TurnUndoneCommand {
                    owner: RuntimeOwner {
                        project_id: page.project_id.clone(),
                        chat_id: page.chat_id.clone(),
                        session_id: turn.session_id.clone(),
                        runtime_epoch: turn.runtime_epoch,
                    },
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
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let page = rt.load_chat_page(&project, &chat).unwrap();

    codex.set_mode("silent");
    let turn = page.turns.as_slice()[0].id.as_str();
    assert!(rt.fork_chat_from_turn(&project, &chat, turn).is_err());
    codex.set_mode("ok");

    send(&rt, &project, &chat, "second");
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.count_rpc("thread/start"), 1);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
}

#[test]
fn a_ninth_project_starts_codex_while_eight_others_keep_it_open() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    for project in 0..=sage_core::limits::LIMITS.process.operational_live_trees {
        codex.chat_with_one_turn_in(&rt, &format!("repo-{project}"));
    }
}

#[test]
fn a_background_command_that_reports_after_later_answers_keeps_the_agent() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    codex.set_mode("background");
    let (project, chat) = codex.chat_with_one_turn(&rt);

    codex.set_mode("output_of_turn-1");
    for (text, answers) in [("second", 2), ("third", 3)] {
        send(&rt, &project, &chat, text);
        codex.wait_turn_complete(&rt, &project, &chat, answers);
        std::thread::sleep(Duration::from_millis(300));
    }
    let page = rt.load_chat_page(&project, &chat).unwrap();
    assert!(page.session_notices.is_empty());
    codex.set_mode("output_of_nothing");
    send(&rt, &project, &chat, "fourth");
    codex.wait_turn_complete(&rt, &project, &chat, 4);
    assert_eq!(
        codex.count_rpc("thread/resume"),
        0,
        "one agent answered all"
    );

    let notices = || {
        let page = rt.load_chat_page(&project, &chat).unwrap();
        page.session_notices
    };
    wait_while("the chat says its agent ended", || notices().is_empty());
    let notices = notices();
    assert!(notices[0].text.as_str().contains("Sage ended the agent"));
}

#[test]
fn an_agent_for_one_folder_says_so_in_a_project_with_two() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let project = rt.create_project(&codex.base.join("repo")).unwrap();
    let project = project.project.unwrap().id;
    let chat = rt.create_chat(&project).unwrap();
    let second = codex.base.join("second");
    std::fs::create_dir(&second).unwrap();
    rt.engine().add_project_root(&project, &second).unwrap();
    let mut events = rt.subscribe_runtime_events();
    send(&rt, &project, &chat, "hello");
    let error = send_error(&mut events);
    assert!(error.contains("one folder only"), "{error}");
}

#[test]
fn a_message_after_the_agent_stopped_in_the_middle_of_a_turn_continues_the_same_conversation() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);

    codex.start_unfinished_turn(&rt, &project, &chat);
    codex.stop_agent(&rt, &project, &chat);
    codex.set_mode("ok");

    send(&rt, &project, &chat, "second");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.count_rpc("thread/start"), 1);
    assert_eq!(codex.count_rpc("thread/resume"), 1);
    assert!(page.session_notices.is_empty());
}

#[test]
fn a_send_keeps_the_newer_access_choice_and_says_when_a_thinking_level_did_not_apply() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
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
    codex.set_mode("no_levels");

    send(M::WorkspaceWrite, Some("high"));
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    let session = page.current_session_id.as_ref().unwrap();
    let saved = rt.settings().chat_access(session.as_str()).unwrap();
    assert_eq!(saved, Some(M::ReadOnly));
    let latest = page.turns.as_slice().first().unwrap();
    assert_eq!(latest.access_mode, Some(M::WorkspaceWrite));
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
    codex.set_mode("ok");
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
        .keep_saved_codex_chats_read_only(rt.engine().database(), 2)
        .unwrap();
    assert_eq!((saved(), draft()), (Some(M::ReadOnly), M::ReadOnly));
    settings
        .set_chat_access(session.as_str(), M::Auto, 3)
        .unwrap();
    settings
        .keep_saved_codex_chats_read_only(rt.engine().database(), 4)
        .unwrap();
    assert_eq!(saved(), Some(M::Auto));
}

#[test]
fn a_chat_whose_agent_failed_before_an_update_continues_the_same_conversation() {
    for gone in [false, true] {
        let codex = FakeCodex::install();
        let (project, chat) = {
            let rt = codex.open_runtime();
            codex.chat_with_one_turn(&rt)
        };
        let rt = codex.open_runtime();
        rt.engine()
            .database()
            .write_connection()
            .unwrap()
            .execute_batch(
                "DELETE FROM chat_session_heads;
                 UPDATE agent_sessions SET state='failed',terminal_at=updated_at;",
            )
            .unwrap();
        if gone {
            codex.set_mode("gone");
        }
        send(&rt, &project, &chat, "second");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/resume"), 1);
        assert_eq!(codex.count_rpc("thread/start"), 1 + usize::from(gone));
        assert_eq!(page.session_notices.len(), usize::from(gone));
    }
}

#[test]
fn a_chat_the_agent_no_longer_has_continues_in_a_new_conversation_and_says_so() {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        codex.chat_with_one_turn(&rt)
    };
    codex.set_mode("gone");
    let rt = codex.open_runtime();

    send(&rt, &project, &chat, "second");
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

    send(&rt, &project, &chat, "third");
    codex.wait_turn_complete(&rt, &project, &chat, 3);
    assert_eq!(codex.count_rpc("thread/start"), 2);
    rt.shutdown_background_workers();

    codex.set_mode("");
    let rt = codex.open_runtime();
    another_agent_answers(&rt, &project, &chat);
    send(&rt, &project, &chat, "fourth");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 5);
    assert_eq!(codex.count_rpc("thread/start"), 2);
    assert!(page.session_notices.is_empty(), "it got what it missed");
}

#[test]
fn a_message_after_sage_ended_in_the_middle_of_a_turn_continues_the_same_conversation() {
    for crashed in [false, true] {
        let codex = FakeCodex::install();
        let left_by_a_crash = codex.base.join("crashed");
        std::fs::create_dir(&left_by_a_crash).unwrap();
        let (project, chat) = {
            let rt = codex.open_runtime();
            let (project, chat) = codex.chat_with_one_turn(&rt);
            codex.start_unfinished_turn(&rt, &project, &chat);
            codex.send_during_the_turn(&rt, &project, &chat, "also this");
            if crashed {
                rt.engine()
                    .database()
                    .connection()
                    .execute(
                        "VACUUM INTO ?1",
                        [left_by_a_crash.join("sage.db").to_string_lossy().as_ref()],
                    )
                    .unwrap();
            }
            (project, chat)
        };
        codex.set_mode("ok");
        let rt = codex.open_runtime_in(if crashed { "crashed" } else { "profile" });

        send(&rt, &project, &chat, "second");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/start"), 1);
        assert_eq!(codex.count_rpc("thread/resume"), 1);
        assert!(page.session_notices.is_empty());
        send(&rt, &project, &chat, "third");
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
    }
}

#[test]
fn a_message_sent_the_moment_an_answer_stops_or_ends_goes_once_and_alone() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    codex.send_during_the_turn(&rt, &project, &chat, "also this");
    codex.set_mode("ok");
    stop_turn(&rt, &project, &chat);
    for (completed, text) in [(2, "second"), (3, "third")] {
        send(&rt, &project, &chat, text);
        codex.wait_turn_complete(&rt, &project, &chat, completed);
    }
    let turns = codex.sent_turns();
    let sent = |turn: usize| turns[turn]["input"][0]["text"].as_str().unwrap();
    assert!(sent(2).contains("\nAssistant: half an answer\n") && sent(2).ends_with("\n\nsecond"));
    assert!(!sent(2).contains("also this"), "{}", sent(2));
    assert_eq!((sent(3), turns.len()), ("third", 4));
}

#[test]
fn stopping_twice_at_once_ends_the_command_and_keeps_the_next_message() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.set_mode("busy_command");
    send(&rt, &project, &chat, "second");
    let runs = codex.base.join("command_runs");
    wait_while("the command runs", || {
        !runs.exists() || current_session(&rt, &project, &chat).state != SessionState::Active
    });
    for _ in 0..2 {
        stop_turn(&rt, &project, &chat);
    }
    codex.set_mode("ok");
    send(&rt, &project, &chat, "next");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert!(page.session_notices.is_empty());
    wait_while("the command ended", || {
        let is_running = std::fs::remove_file(&runs).is_ok();
        std::thread::sleep(Duration::from_millis(500));
        is_running
    });
}

#[test]
fn stopping_while_the_models_are_read_does_not_hold_up_the_next_message() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let project = rt.create_project(&codex.base.join("repo")).unwrap();
    let project = project.project.unwrap().id;
    let chat = rt.create_chat(&project).unwrap();
    codex.set_mode("silent_models");
    send(&rt, &project, &chat, "first");
    wait_while("the models are being read", || {
        codex.count_rpc("model/list") == 0
    });
    assert!(rt.cancel_pending_send(&chat));
    codex.set_mode("ok");
    send(&rt, &project, &chat, "second");
    codex.wait_turn_complete(&rt, &project, &chat, 1);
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
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.stop_agent(&rt, &project, &chat);
        let before = codex.count_rpc(reached);
        codex.set_mode(mode);
        send(&rt, &project, &chat, "stopped");
        let deadline = Instant::now() + Duration::from_secs(10);
        std::thread::sleep(Duration::from_millis(1));
        while mode != "ok" && codex.count_rpc(reached) == before
            || mode == "busy" && rt.is_send_in_flight(&chat)
        {
            assert!(Instant::now() < deadline, "{mode}: the agent starts again");
            std::thread::sleep(Duration::from_millis(5));
        }
        rt.cancel_pending_send(&chat);
        codex.set_mode("ok");
        send(&rt, &project, &chat, "next");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert!(page.turns.as_slice().iter().all(|t| t.state.is_terminal()));
        let last = codex.sent_turns().pop().unwrap()["input"][0]["text"].to_string();
        assert!(last.ends_with("next\""), "{mode}: {last}");
    }
}

#[gpui::test]
fn a_waiting_message_goes_out_however_the_chat_learns_that_the_answer_ended(
    cx: &mut TestAppContext,
) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.set_mode("busy_until_ok");
    send(&rt, &project, &chat, "look around");
    wait_while("the answer started", || {
        let turn = latest_turn(&rt, &project, &chat);
        turn.state.is_terminal() || turn.items.as_slice().len() < 2
    });
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    state.update(vcx, |s, cx| {
        assert!(s.queue_prompt(&chat, "/next".into(), cx));
    });
    codex.set_mode("ok");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    state.update(vcx, |s, cx| {
        assert_eq!(s.queued_prompts_for(&chat).len(), 1);
        s.apply_chat_page_update(&project, &chat, page, false, cx);
    });
    settle_while(vcx, "the message went out", || codex.sent_turns().len() < 3);
}

#[gpui::test]
fn waiting_messages_go_out_one_by_one_when_an_answer_ends_at_once(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.set_mode("busy_until_ok");
    send(&rt, &project, &chat, "look around");
    wait_while("the answer started", || {
        let turn = latest_turn(&rt, &project, &chat);
        turn.state.is_terminal() || turn.items.as_slice().len() < 2
    });
    let mut events = rt.subscribe_runtime_events();
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    state.update(vcx, |s, cx| {
        for text in ["/one", "/two"] {
            assert!(s.queue_prompt(&chat, text.into(), cx));
        }
    });
    codex.set_mode("ok");
    for left in [1, 0] {
        codex.wait_turn_complete(&rt, &project, &chat, 3 - left);
        wait_while("the send ended", || rt.is_send_in_flight(&chat));
        wait_while("the next message goes out", || {
            while let Ok(event) = events.try_recv() {
                state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
            }
            vcx.executor().advance_clock(Duration::from_millis(50));
            settle(vcx);
            state.read_with(vcx, |s, _| s.queued_prompts_for(&chat).len() > left)
        });
    }
    codex.wait_turn_complete(&rt, &project, &chat, 4);
    let turns = codex.sent_turns();
    let sent = turns[2..].iter().map(|turn| &turn["input"][0]["text"]);
    assert_eq!(sent.collect::<Vec<_>>(), ["/one", "/two"]);
}

#[gpui::test]
fn a_message_typed_right_after_stop_is_not_added_to_the_stopped_answer(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    codex.set_mode("ignores_stop");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    state.update(vcx, |s, cx| {
        assert!(s.is_chat_busy(&chat));
        s.cancel_active_send_or_turn(&chat, cx);
        assert!(!s.is_chat_busy(&chat));
        s.queue_prompt(&chat, "next".into(), cx);
        assert!(!s.queued_prompts[&chat][0].steering);
    });
}

#[test]
fn a_stop_as_the_answer_starts_or_ends_shows_as_stopped_and_loses_nothing() {
    for (mode, next) in [("finishes", "next"), ("ignores_stop", "half an")] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.start_unfinished_turn(&rt, &project, &chat);
        codex.set_mode(mode);
        stop_turn(&rt, &project, &chat);
        send(&rt, &project, &chat, "next");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        let stopped = &page.turns.as_slice()[1];
        assert_eq!(
            stopped.terminal_reason.as_ref().map(|reason| reason.kind),
            Some(TurnTerminalReason::CancelledByUser)
        );
        let sent = codex.sent_turns()[2]["input"][0]["text"].to_string();
        assert!(sent.contains(next), "{mode}: {sent}");
    }
}

#[test]
fn an_agent_that_ignores_stop_or_dies_never_holds_the_chat() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    codex.start_unfinished_turn(&rt, &project, &chat);
    wait_while("the answer started", || {
        latest_turn(&rt, &project, &chat).items.as_slice().len() < 2
    });
    codex.set_mode("ignores_stop");
    stop_turn(&rt, &project, &chat);
    send(&rt, &project, &chat, "next");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert!(
        page.session_notices[0]
            .text
            .as_str()
            .contains("did not stop")
    );
    assert_eq!(codex.sent_turns()[2]["threadId"], "thr-parent");

    drop(rt);
    let rt = codex.open_runtime();
    let mut events = rt.subscribe_runtime_events();
    let resumes = codex.count_rpc("thread/resume");
    let lists = codex.count_rpc("model/list");
    codex.set_mode("silent_models");
    send(&rt, &project, &chat, "lost");
    wait_while("the models are being read", || {
        codex.count_rpc("thread/resume") <= resumes || codex.count_rpc("model/list") <= lists
    });
    codex.set_mode("stopped");
    wait_while("the message failed at once", || {
        !matches!(
            events.try_recv(),
            Ok(RuntimeEvent::Host(env)) if matches!(env.event, HostEvent::SendFailed { .. })
        )
    });
    codex.set_mode("ok");
    send(&rt, &project, &chat, "later");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 3);
    assert!(page.session_notices.is_empty());
}

#[test]
fn a_chat_waits_for_an_update_when_its_agent_is_older_than_before() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    drop(rt);

    let current = sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
    codex.set_version(current, "0.147.0");
    let rt = codex.open_runtime();
    let mut events = rt.subscribe_runtime_events();
    send(&rt, &project, &chat, "second");
    let error = send_error(&mut events);
    let used = format!("was last used with version {current} of its agent");
    assert!(
        error.contains(&used) && error.contains("0.147.0"),
        "{error}"
    );
    assert!(error.contains("Update the agent"), "{error}");
    drop(rt);

    codex.set_version("0.147.0", current);
    let rt = codex.open_runtime();
    send(&rt, &project, &chat, "second");
    let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.sent_turns()[1]["threadId"], "thr-parent");
    assert!(page.session_notices.is_empty());
}

#[test]
fn a_chat_that_never_started_begins_with_the_agent_installed_now() {
    let codex = FakeCodex::install();
    let current = sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
    for (before, after) in [(current, "0.175.0"), ("0.175.0", current)] {
        let rt = codex.open_runtime_in(before);
        let project = rt.create_project(&codex.base.join("repo")).unwrap();
        let project = project.project.unwrap().id;
        let chat = rt.create_chat(&project).unwrap();
        codex.set_mode("signed_out");
        let mut events = rt.subscribe_runtime_events();
        send(&rt, &project, &chat, "first");
        assert!(send_error(&mut events).contains("needs sign-in"));
        drop(rt);

        codex.set_version(before, after);
        codex.set_mode("ok");
        let rt = codex.open_runtime_in(before);
        send(&rt, &project, &chat, "first");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 1);
        assert!(page.session_notices.is_empty());
        assert_eq!(page.turns.as_slice().len(), 1);
        assert_eq!(codex.sent_turns().last().unwrap()["effort"], "high");
    }
}

#[test]
fn a_chat_waits_for_the_config_directory_it_was_used_with() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    drop(rt);

    let rt = codex.open_runtime();
    codex.choose_config_dir(&rt, "other-home");
    let mut events = rt.subscribe_runtime_events();
    send(&rt, &project, &chat, "second");
    let error = send_error(&mut events);
    assert!(error.contains("another config directory"), "{error}");

    codex.choose_config_dir(&rt, "codex-home");
    send(&rt, &project, &chat, "second");
    codex.wait_turn_complete(&rt, &project, &chat, 2);
    assert_eq!(codex.sent_turns()[1]["threadId"], "thr-parent");
}

#[test]
fn a_conversation_that_cannot_be_reopened_says_so_and_keeps_trying() {
    for failure in ["damaged", "stops_while_loading"] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.stop_agent(&rt, &project, &chat);

        codex.set_mode(failure);
        let mut events = rt.subscribe_runtime_events();
        send(&rt, &project, &chat, "second");
        let error = send_error(&mut events);
        assert!(
            error.contains("The agent could not reopen this conversation. Send again to retry"),
            "{failure}: {error}"
        );

        codex.set_mode("ok");
        send(&rt, &project, &chat, "second");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(codex.count_rpc("thread/start"), 1);
        assert_eq!(codex.count_rpc("thread/resume"), 2);
        assert!(page.session_notices.is_empty());
    }
}

#[test]
fn a_chat_that_already_lost_its_conversation_says_so() {
    for changed_harness in [false, true] {
        let codex = FakeCodex::install();
        let (project, chat) = {
            let rt = codex.open_runtime();
            codex.chat_with_one_turn(&rt)
        };
        let rt = codex.open_runtime();
        rt.engine()
            .database()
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
        send(&rt, &project, &chat, "second");
        codex.wait_turn_complete(&rt, &project, &chat, 2);
        rt.engine()
            .database()
            .write_connection()
            .unwrap()
            .execute_batch("DELETE FROM acp_session_surfaces;")
            .unwrap();
        codex.stop_agent(&rt, &project, &chat);
        codex.set_mode("ok");

        send(&rt, &project, &chat, "third");
        let page = codex.wait_turn_complete(&rt, &project, &chat, 3);
        assert_eq!(codex.count_rpc("thread/start"), 2);
        assert_eq!(page.session_notices.len(), 1);
    }
}

#[test]
fn a_fork_continues_after_a_restart_and_is_not_repeated_when_signed_out() {
    let codex = FakeCodex::install();
    let repo = codex.base.join("repo");
    let (proj_id, child1_id, child2_id, left_archived) = {
        let rt = codex.open_runtime();
        let proj = rt.create_project(&repo).unwrap().project.unwrap();
        let parent_id = rt.create_chat(&proj.id).unwrap();
        send(&rt, &proj.id, &parent_id, "hello parent");
        let parent_page = codex.wait_turn_complete(&rt, &proj.id, &parent_id, 1);
        let turn1 = parent_page.turns.as_slice()[0].id.as_str().to_owned();
        let c1 = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        let c2 = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        let left_archived = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        let used_at_once = rt
            .fork_chat_from_turn(&proj.id, &parent_id, &turn1)
            .unwrap();
        for (chat, turns) in [(&used_at_once, 2), (&parent_id, 2)] {
            send(&rt, &proj.id, chat, "right after the fork");
            codex.wait_turn_complete(&rt, &proj.id, chat, turns);
        }
        codex.stop_agent(&rt, &proj.id, &parent_id);
        codex.set_mode("slow_resume");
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
            send(&rt, &proj.id, &parent_id, "during the fork");
            fork.join()
                .unwrap()
                .expect("the fork outlives a new message");
        });
        codex.wait_turn_complete(&rt, &proj.id, &parent_id, 3);
        codex.set_mode("ok");
        (proj.id, c1, c2, left_archived)
    };

    codex.set_mode("not_found");
    let forks_before_not_found = codex.count_rpc("thread/fork");
    {
        let rt = codex.open_runtime();
        let session = current_session(&rt, &proj_id, &child1_id).id;
        assert_eq!(
            rt.settings().chat_access(session.as_str()).unwrap(),
            Some(M::WorkspaceWrite)
        );
        send(&rt, &proj_id, &child1_id, "after restart");
        let c1_page = codex.wait_turn_complete(&rt, &proj_id, &child1_id, 2);
        assert_eq!(codex.count_rpc("thread/fork"), forks_before_not_found + 1);
        assert_eq!(c1_page.sessions.as_slice().len(), 2);
        std::fs::write(codex.base.join("thr-fork-4.writer"), "archived").unwrap();
        send(&rt, &proj_id, &left_archived, "unarchived");
        codex.wait_turn_complete(&rt, &proj_id, &left_archived, 2);
    }

    codex.set_mode("signed_out");
    let forks_before_auth = codex.count_rpc("thread/fork");
    {
        let rt = codex.open_runtime();
        let mut rx = rt.subscribe_runtime_events();
        send(&rt, &proj_id, &child2_id, "while signed out");
        let mut error = String::new();
        wait_while("the message was refused", || {
            if let Ok(RuntimeEvent::Host(env)) = rx.try_recv()
                && let HostEvent::SendFailed { error: failed, .. } = env.event
            {
                error = failed;
            }
            error.is_empty()
        });
        assert!(error.to_ascii_lowercase().contains("sign-in"), "{error}");
        assert_eq!(codex.count_rpc("thread/fork"), forks_before_auth);
    }
}

#[gpui::test]
fn a_message_sent_during_an_answer_stays_visible_between_the_folded_work(cx: &mut TestAppContext) {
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
    let answer = "wmd-primary-item-1-2";
    for (state, items, answer, last) in [
        (
            TurnState::Running,
            7,
            Some(answer),
            "turn-work-preview-turn-1",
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
        let (_folder, rt, mut page) = empty_chat();
        let contents = contents[..items].iter().cloned();
        let shown = turn(
            &page,
            1,
            state,
            contents.map(|content| (None, content)).collect(),
        );
        page.turns = BoundedVec::new("turns", vec![shown]).unwrap();
        let (_, vcx) = show_chat(cx, rt, page);
        let mut shown_above = gpui::px(0.0);
        for part in [
            Some("user-prompt-primary-item-1-0"),
            Some("turn-work-hdr:closed:Worked · 1 action"),
            answer,
            Some("user-prompt-primary-item-1-3"),
            Some(last),
            (items == 7).then_some("md-primary-item-1-6"),
        ]
        .into_iter()
        .flatten()
        {
            let top = vcx.debug_bounds(part).expect(part).top();
            assert!(top > shown_above, "{part} is out of order while {state:?}");
            shown_above = top;
        }
    }
}

#[gpui::test]
fn a_command_that_still_runs_is_shown_under_a_message_sent_meanwhile(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let tool = |name: &str| ItemContent::ToolCall {
        presentation: ToolPresentation::Other {
            label: words(name),
            raw_kind: None,
        },
        input_summary: None,
        output_summary: None,
    };
    let contents = vec![
        (None, says(TextRole::User, "first request")),
        (Some(ToolState::Completed), tool("done")),
        (Some(ToolState::InProgress), tool("still running")),
        (
            None,
            ItemContent::UserPrompt {
                text: words("sent meanwhile"),
            },
        ),
    ];
    let shown = turn(&page, 1, TurnState::Running, contents);
    page.turns = BoundedVec::new("turns", vec![shown]).unwrap();
    let (_, vcx) = show_chat(cx, rt, page);
    let done = "turn-work-hdr:closed:Worked · 1 action";
    assert!(vcx.debug_bounds(done).is_some());
    let message = vcx.debug_bounds("user-prompt-primary-item-1-3").unwrap();
    let running = vcx.debug_bounds("turn-work-preview-turn-1").unwrap();
    assert!(running.top() > message.top());
}

#[test]
fn an_accepted_plan_reads_without_marks_in_the_message_that_starts_it() {
    let text = "Implement this plan:\n\n## Voucher\n\n- **Add** `a.js`";
    let shown = |text: &str| parse_user_bubble_segments(text);
    let read = "Implement this plan:\n\nVoucher\n\n- Add a.js".to_owned();
    assert_eq!(shown(text), [UserBubbleSegment::Prose(read)]);
    let typed = "## My own **text**";
    assert_eq!(shown(typed), [UserBubbleSegment::Prose(typed.into())]);
}

#[gpui::test]
fn commands_and_tools_named_in_any_language_are_shown(cx: &mut TestAppContext) {
    let command = ToolPresentation::Execute {
        label: words("cd été"),
        display_command: None,
        cwd: None,
        exit_code: Some(0),
        output_tail: None,
        output_truncated: false,
        output_head: None,
        output_total_bytes: None,
        output_omitted_bytes: None,
        output_omitted_lines: None,
        output_spill: None,
        resources: BoundedVec::default(),
        activity: Default::default(),
    };
    let other = ToolPresentation::Other {
        label: words("git add été"),
        raw_kind: None,
    };
    for presentation in [command, other] {
        let (_folder, rt, mut page) = empty_chat();
        let tool = ItemContent::ToolCall {
            presentation,
            input_summary: None,
            output_summary: None,
        };
        let said = vec![(None, says(TextRole::User, "Go on")), (None, tool)];
        let shown = turn(&page, 2, TurnState::Completed, said);
        let long = says(TextRole::Assistant, &"A line\n\n".repeat(60));
        let older = turn(&page, 1, TurnState::Completed, vec![(None, long)]);
        page.turns = BoundedVec::new("turns", vec![shown, older]).unwrap();
        let (_, vcx) = show_chat(cx, rt, page);
        let closed = "turn-work-hdr:closed:Worked for 3s · 1 action";
        let before = vcx.debug_bounds(closed).unwrap();
        click(vcx, closed);
        settle(vcx);
        let opened = vcx.debug_bounds("turn-work-hdr:open:Worked for 3s · 1 action");
        assert_eq!(opened, Some(before), "the header stays under the pointer");
    }
}

#[gpui::test]
fn work_after_an_accepted_plan_stays_below_it_and_the_answer_is_in_sight(cx: &mut TestAppContext) {
    let thought = || ItemContent::ThoughtSummary {
        summary: words("Checking"),
        duration_ms: Some(3_000),
        estimated_tokens: None,
    };
    let contents = [
        says(TextRole::User, "first request"),
        thought(),
        ItemContent::ToolCall {
            presentation: ToolPresentation::SwitchMode {
                label: words("Ready to code?"),
                mode_id: None,
                mode_label: None,
                plan_markdown: Some(words(&"1. Change one more file\n\n".repeat(60))),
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
    let (_folder, rt, page) = empty_chat();
    let turn_at = |count: usize, state| {
        let contents = contents[..count].iter().cloned();
        turn(
            &page,
            1,
            state,
            contents.map(|content| (None, content)).collect(),
        )
    };
    let mut first = page.clone();
    first.turns = BoundedVec::new("turns", vec![turn_at(2, TurnState::Running)]).unwrap();
    let (state, vcx) = show_chat(cx, rt, first);
    for count in 3..=6 {
        update_turns(&state, vcx, vec![turn_at(count, TurnState::Running)]);
    }
    update_turns(&state, vcx, vec![turn_at(7, TurnState::Completed)]);
    let whole = vcx.debug_bounds("turn-row-turn-1").unwrap();
    let mut shown_above = whole.top();
    for part in [
        "transcript-plan-card-switch-primary-item-1-2",
        "user-prompt-primary-item-1-4",
        "turn-work-hdr:closed:Worked for 3s · 1 action",
    ] {
        let top = vcx.debug_bounds(part).expect(part).top();
        assert!(top > shown_above, "{part} is out of order");
        shown_above = top;
    }
    let seen = vcx.debug_bounds("chat-scope-primary").unwrap();
    assert!(shown_above < whole.bottom() && whole.bottom() < seen.bottom());
}

#[gpui::test]
fn a_chat_that_was_planning_still_plans_after_a_restart(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        state.update(vcx, |s, _| s.set_plan_mode(&chat, true));
        (project, chat)
    };

    let rt = codex.open_runtime();
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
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
}

#[gpui::test]
fn a_plan_cut_off_by_a_restart_is_retried_as_a_plan(cx: &mut TestAppContext) {
    use sage_gpui_core::state::DRAFT_CHAT_KEY;
    let codex = FakeCodex::install();
    let (project, chat) = {
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        let state = cx.new(|_| WorkbenchState::new(rt.clone()));
        state.update(cx, |s, _| s.set_plan_mode(DRAFT_CHAT_KEY, true));
        codex.set_mode("busy");
        let mut plan = codex_prompt(&project, &chat, Some("high"), "add a file");
        plan.access_mode = M::Plan;
        rt.send_prompt_async(plan, Box::new(|| ()));
        wait_while("the agent got it", || codex.sent_turns().len() < 2);
        (project, chat)
    };

    codex.set_mode("ok");
    let rt = codex.open_runtime();
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let cut_off = page.turns.as_slice()[0].clone();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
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
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "like this");
        prompt.images = vec![(ImageMediaType::Png, noisy_picture(side))];
        rt.send_prompt_async(prompt, Box::new(|| ()));
        known += 1;
        codex.wait_turn_complete(&rt, &project, &chat, known);
        let first = pictures_sent();
        assert!(first.1.starts_with("data:image/"), "{side}");
        if restarts {
            drop(rt);
            rt = codex.open_runtime();
        }
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let turn = page.turns.as_slice()[0].clone();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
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
    }
}

#[gpui::test]
fn a_message_sent_while_the_agent_asks_declines_the_request_and_reaches_the_agent(
    cx: &mut TestAppContext,
) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    state.update(vcx, |s, cx| {
        let picture = vec![(ImageMediaType::Png, noisy_picture(8))];
        let text = "count them instead".into();
        assert!(s.queue_prompt_with_plan_and_images(&chat, text, false, picture, cx));
    });
    settle_while(vcx, "the agent got it", || {
        codex.count_rpc("turn/steer") == 0
    });
    let log = codex.rpc_log();
    let declined = log.find(r#""decision":"decline""#).expect("declined");
    assert!(declined < log.find("count them instead").unwrap(), "{log}");
    assert!(log.contains("data:image/png;base64,"), "{log}");

    codex.stop_agent(&rt, &project, &chat);
    codex.set_mode("ok");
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
        let (project, chat) = codex.chat_that_is_asked(&rt, mode);
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let target = (page.turns.as_slice().iter())
            .flat_map(|turn| turn.items.as_slice())
            .find_map(PermissionTarget::from_item)
            .unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        vcx.executor().advance_clock(Duration::from_secs(1));
        state.update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
        settle(vcx);
        if already_answered {
            rt.resolve_permission(sage_acp_service::PermissionDecisionIntent {
                owner: target.owner,
                turn_id: target.turn_id,
                request_id: target.request_id,
                decision: PermissionDecision::DENY,
            })
            .unwrap();
        }
        vcx.simulate_input("postgres");
        vcx.simulate_keystrokes("enter");
        settle_while(vcx, "the agent got it", || {
            !codex.rpc_log().contains("postgres")
        });
        std::thread::sleep(Duration::from_millis(200));
        settle(vcx);
        let log = codex.rpc_log();
        assert_eq!(log.matches("postgres").count(), 1, "{mode}: {log}");
        let answered = log.contains(r#""answers":["user_note: postgres"]"#);
        assert_eq!(answered, is_answer, "{mode}: {log}");
        assert_eq!(codex.count_rpc("turn/steer"), usize::from(!is_answer));
    }
}

#[test]
fn a_question_codex_asks_while_it_works_is_answered_during_the_turn_or_ends_with_stop() {
    for stops in [false, true] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_that_is_asked(&rt, "asks_while_working");
        if stops {
            stop_turn(&rt, &project, &chat);
            wait_while("the turn ended", || {
                !latest_turn(&rt, &project, &chat).state.is_terminal()
            });
            let ended = latest_turn(&rt, &project, &chat).state;
            assert_eq!(ended, TurnState::Cancelled);
            assert_eq!(codex.count_rpc("turn/interrupt"), 1);
            assert!(rt.open_requests().unwrap().is_empty());
            continue;
        }
        let targets = || -> Vec<_> {
            let turn = latest_turn(&rt, &project, &chat);
            let items = turn.items.as_slice().iter();
            items.filter_map(PermissionTarget::from_item).collect()
        };
        let [target] = targets().try_into().ok().expect("one card");
        let answers = serde_json::json!([{"questionId": "0", "selectedOption": "SQLite"}]);
        rt.resolve_permission(sage_acp_service::PermissionDecisionIntent {
            owner: target.owner,
            turn_id: target.turn_id,
            request_id: target.request_id,
            decision: PermissionDecision::Answer(serde_json::from_value(answers).unwrap()),
        })
        .unwrap();
        wait_while("the agent got it", || codex.count_rpc("turn/steer") == 0);
        let log = codex.rpc_log();
        let steer = log.lines().find(|line| line.contains("turn/steer"));
        let steer: serde_json::Value = serde_json::from_str(steer.unwrap()).unwrap();
        let text = steer["params"]["input"][0]["text"].as_str().unwrap();
        let reply = text
            .strip_prefix("<send_user_message_question_reply>")
            .and_then(|text| text.strip_suffix("</send_user_message_question_reply>"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(reply.unwrap()).unwrap(),
            serde_json::json!([{
                "questionItemId": r#"["request_user_input_async","ask",0]"#,
                "question": "Which database?",
                "answer": "SQLite",
            }])
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(targets().is_empty());
        let working = !latest_turn(&rt, &project, &chat).state.is_terminal();
        assert!(working, "Codex works on");
    }
}

#[gpui::test]
fn the_button_says_whether_the_agent_reads_the_message_now_or_later(cx: &mut TestAppContext) {
    for (mode, reads_now, text, says) in [
        ("busy", true, "hi", "Send: now, while the agent works"),
        ("busy", true, "/hi", "Queue: sends after the agent's answer"),
        ("busy", true, "/plan", "Run: a command of Sage, at once"),
        ("busy", true, "/model", "Run: a command of Sage, at once"),
        (
            "busy",
            true,
            "/access",
            "Wait for the current turn to finish before changing access mode.",
        ),
        ("busy", false, "hi", "Queue: sends after the agent's answer"),
        ("asks", true, "hi", "Send: declines the open request first"),
        (
            "asks",
            false,
            "hi",
            "Queue: declines the open request, then sends after the agent's answer",
        ),
        ("asks_question", true, "hi", "Send: answers the question"),
        (
            "asks_secret",
            true,
            "hi",
            "Send: declines the open request first",
        ),
    ] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let mut page = if mode == "busy" {
            let (project, chat) = codex.chat_with_one_turn(&rt);
            let prompt = codex_prompt(&project, &chat, Some("high"), "look around");
            codex.half_answered(&rt, &project, &chat, prompt)
        } else {
            let (project, chat) = codex.chat_that_is_asked(&rt, mode);
            rt.load_chat_page(&project, &chat).unwrap()
        };
        let chat = page.chat_id.as_str().to_owned();
        let mut sessions = page.sessions.as_slice().to_vec();
        for session in &mut sessions {
            session.capabilities.active_turn_steer = reads_now;
        }
        page.sessions = BoundedVec::new("sessions", sessions).unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        state.update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
        settle(vcx);
        vcx.simulate_input(text);
        settle(vcx);
        assert!(
            vcx.debug_bounds(says).is_some(),
            "{mode} {reads_now} {text}"
        );
        let sent = if reads_now {
            "Sent message to chat."
        } else {
            "Queued message for active chat."
        };
        let declined = if mode == "busy" {
            ""
        } else {
            " The open request is declined."
        };
        state.update(vcx, |s, cx| {
            assert!(s.queue_comment(&chat, "a comment".into(), "message", cx));
            let notice = s.toasts.last().map(|toast| toast.message.to_string());
            assert_eq!(notice, Some(format!("{sent}{declined}")), "{mode}");
        });
    }
}

#[gpui::test]
fn a_plan_message_reaches_a_running_turn_only_while_that_turn_plans(cx: &mut TestAppContext) {
    for (running, reaches_it) in [(M::Plan, true), (M::Ask, false)] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        let mut prompt = codex_prompt(&project, &chat, Some("high"), "look around");
        prompt.access_mode = running;
        let page = codex.half_answered(&rt, &project, &chat, prompt);
        let mut events = rt.subscribe_runtime_events();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        state.update(vcx, |s, cx| {
            assert!(s.queue_prompt_with_plan(&chat, "tests too".into(), true, cx));
        });
        let mut answered = None;
        wait_while("the message is accepted or held", || {
            answered = match events.try_recv() {
                Ok(RuntimeEvent::Host(env)) => match env.event {
                    HostEvent::SteerAccepted { .. } => Some(true),
                    HostEvent::SteerFallback { .. } => Some(false),
                    _ => None,
                },
                Ok(RuntimeEvent::Local(BackendEvent::SteerAccepted { .. })) => Some(true),
                Ok(RuntimeEvent::Local(BackendEvent::SteerFallback { .. })) => Some(false),
                _ => None,
            };
            answered.is_none()
        });
        assert_eq!(answered, Some(reaches_it), "{running:?}");
        assert_eq!(codex.count_rpc("turn/steer"), usize::from(reaches_it));
    }
}

#[gpui::test]
fn a_message_reaches_the_turn_after_the_chat_changed_its_model(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    codex.set_mode("two_models");
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let mut prompt = codex_prompt(&project, &chat, None, "look around");
    prompt.model_id = Some("gpt-own".into());
    let page = codex.half_answered(&rt, &project, &chat, prompt);
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    state.update(vcx, |s, cx| {
        let model = s.selection_for_chat(&chat).model_id;
        assert_eq!(model.as_deref(), Some("gpt-own"));
        assert!(s.queue_prompt(&chat, "tests too".into(), cx));
    });
    wait_while("the agent got it", || codex.count_rpc("turn/steer") == 0);
}

#[test]
fn a_message_that_meets_a_turn_begun_meanwhile_goes_into_that_turn() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let begun = codex_prompt(&project, &chat, Some("high"), "look around");
    codex.half_answered(&rt, &project, &chat, begun);
    send(&rt, &project, &chat, "tests too");
    wait_while("the message was delivered", || rt.is_send_in_flight(&chat));
    assert_eq!(codex.count_rpc("turn/steer"), 1);
    let items = latest_turn(&rt, &project, &chat).items;
    let mut texts = items
        .as_slice()
        .iter()
        .map(|item| format!("{:?}", item.content));
    assert!(texts.any(|text| text.contains("tests too")));
}

#[test]
fn a_codex_chat_goes_on_after_it_moves_into_a_project() {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    codex.set_mode("one_writer");
    let folder = codex.base.join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let project = rt.create_project(&folder).unwrap().project.unwrap().id;
    for from_the_composer in [true, false] {
        let chat = rt.create_private_chat().unwrap();
        let private = rt.engine().database().active_project_id().unwrap().unwrap();
        send(&rt, &private, &chat, "first");
        codex.wait_turn_complete(&rt, &private, &chat, 1);
        if from_the_composer {
            rt.set_private_chat_project(&chat, Some(&project)).unwrap();
        } else {
            rt.move_chat(&private, &project, &chat).unwrap();
        }
        send(&rt, &project, &chat, "second");
        codex.wait_turn_complete(&rt, &project, &chat, 2);
        codex.stop_agent(&rt, &project, &chat);
        codex.set_mode("one_writer");
    }
}

#[gpui::test]
fn a_question_codex_ends_its_turn_with_stays_open_until_it_is_answered(cx: &mut TestAppContext) {
    let sent = |codex: &FakeCodex| {
        let input = codex.sent_turns().last().unwrap()["input"].clone();
        input[0]["text"].as_str().unwrap().to_owned()
    };
    for reply in ["card", "message", "skip"] {
        let codex = FakeCodex::install();
        let (project, chat) = {
            let rt = codex.open_runtime();
            let (project, chat) = codex.chat_with_one_turn(&rt);
            codex.set_mode("asks_and_ends");
            send(&rt, &project, &chat, "which database?");
            codex.wait_turn_complete(&rt, &project, &chat, 2);
            assert_eq!(rt.open_requests().unwrap().len(), 1);
            (project, chat)
        };
        let rt = codex.open_runtime();
        codex.set_mode("ok");
        assert_eq!(rt.open_requests().unwrap().len(), 1, "after a restart");
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        wait_while("the card is shown", || {
            settle(vcx);
            vcx.debug_bounds("q-reply").is_none()
        });
        vcx.executor().advance_clock(Duration::from_secs(1));
        settle(vcx);
        match reply {
            "card" => {
                click(vcx, "q-reply");
                vcx.simulate_input("DuckDB");
                settle(vcx);
                click(vcx, "q-submit-primary");
            }
            "message" => {
                state.update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
                settle(vcx);
                vcx.simulate_input("stop asking");
                vcx.simulate_keystrokes("enter");
            }
            _ => click(vcx, "q-deny-primary"),
        }
        settle_while(vcx, "the question closed", || {
            !rt.open_requests().unwrap().is_empty()
        });
        assert!(vcx.debug_bounds("q-reply").is_none(), "{reply}");
        if reply == "skip" {
            assert_eq!(codex.sent_turns().len(), 2);
            continue;
        }
        settle_while(vcx, "the agent got it", || codex.sent_turns().len() < 3);
        let expected = match reply {
            "card" => "Which database?\nDuckDB",
            _ => "stop asking",
        };
        assert_eq!(sent(&codex), expected);
    }
}

#[test]
fn a_question_that_codex_took_back_or_whose_turn_was_undone_stays_closed() {
    for (mode, open) in [("asks_and_takes_back", 0), ("asks_and_ends", 1)] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_with_one_turn(&rt);
        codex.set_mode(mode);
        send(&rt, &project, &chat, "which database?");
        codex.wait_turn_complete(&rt, &project, &chat, 2);
        assert_eq!(rt.open_requests().unwrap().len(), open, "{mode}");
        let turn = latest_turn(&rt, &project, &chat);
        let session = turn.session_id.as_str();
        rt.rewind_chat_to_turn(&project, &chat, session, turn.id.as_str(), false)
            .unwrap();
        assert!(rt.open_requests().unwrap().is_empty(), "{mode}");
    }
}

#[gpui::test]
fn an_answer_typed_on_the_card_reaches_the_agent_by_enter_and_by_button(cx: &mut TestAppContext) {
    for mode in ["asks_choice", "asks_question"] {
        for by_button in [false, true] {
            let codex = FakeCodex::install();
            let rt = codex.open_runtime();
            let (project, chat) = codex.chat_that_is_asked(&rt, mode);
            let page = rt.load_chat_page(&project, &chat).unwrap();
            let (state, vcx) = show_chat(cx, rt.clone(), page);
            vcx.executor().advance_clock(Duration::from_secs(1));
            settle(vcx);
            let asks_for_answer =
                |vcx: &mut VisualTestContext| vcx.debug_bounds("q-missing-primary").is_some();
            let open = |vcx: &mut VisualTestContext, chat| {
                state.update(vcx, |s, cx| {
                    s.active_chat_id = chat;
                    cx.notify();
                });
                settle(vcx);
            };
            if mode == "asks_question" {
                click(vcx, "q-submit-primary");
                assert!(asks_for_answer(vcx), "an empty answer is not sent");
                open(vcx, None);
                assert!(!asks_for_answer(vcx), "the hint stays with its chat");
                open(vcx, Some(chat.clone()));
                vcx.executor().advance_clock(Duration::from_secs(1));
            }
            click(vcx, "q-reply");
            vcx.simulate_input("postgres");
            settle(vcx);
            assert!(!asks_for_answer(vcx), "the hint leaves with the answer");
            if by_button {
                click(vcx, "q-submit-primary");
            } else {
                vcx.simulate_keystrokes("enter");
            }
            settle_while(vcx, "the agent got it", || {
                !codex.rpc_log().contains("postgres")
            });
            std::thread::sleep(Duration::from_millis(200));
            settle(vcx);
            assert_eq!(codex.rpc_log().matches("postgres").count(), 1, "{mode}");
        }
    }
}

#[gpui::test]
fn a_picture_an_agent_reads_is_shown_once(cx: &mut TestAppContext) {
    let ProjectWithChat {
        folder,
        runtime: rt,
        project,
        chat,
    } = ProjectWithChat::new();
    let mut page = rt.load_chat_page(&project.id, &chat).unwrap();
    let read = |name: &str| {
        let file = SafeResourceLocation::Resource {
            resource: SafeResourceRef {
                root_id: SageRootId::parse(&project.roots[0].id).unwrap(),
                relative_path: words(name),
            },
        };
        let presentation = ToolPresentation::Read {
            label: words(name),
            resources: BoundedVec::new("resources", vec![file]).unwrap(),
            line_start: None,
            line_end: None,
        };
        ItemContent::ToolCall {
            presentation,
            input_summary: None,
            output_summary: None,
        }
    };
    let picture = |bytes: &[u8]| ItemContent::Image {
        media_type: ImageMediaType::Png,
        data_url: words(&format!("data:image/png;base64,{}", STANDARD.encode(bytes))),
        source: ImageSource::Agent,
    };
    let turns = [(1, 1), (2, 30)].map(|(ordinal, files)| {
        let mut contents = Vec::new();
        for at in 0..=files {
            let shade = (ordinal * 40 + at) as u8;
            let png = sage_workbench_store::encode_bgra_png(8, 8, &[shade; 8 * 8 * 4]).unwrap();
            if at < files {
                let name = format!("shot-{ordinal}-{at}.png");
                std::fs::write(folder.join("repo").join(&name), &png).unwrap();
                contents.push((Some(ToolState::Completed), read(&name)));
            }
            contents.push((None, picture(&png)));
        }
        turn(&page, ordinal, TurnState::Completed, contents)
    });
    page.turns = BoundedVec::new("turns", turns.to_vec()).unwrap();
    let (_, vcx) = show_chat(cx, rt, page);
    settle(vcx);
    for (last, after) in [
        ("img-thumb-primary-turn-1-1", "img-thumb-primary-turn-1-2"),
        ("img-thumb-primary-turn-2-15", "img-thumb-primary-turn-2-16"),
    ] {
        assert!(vcx.debug_bounds(last).is_some(), "{last}");
        assert!(vcx.debug_bounds(after).is_none(), "{after}");
    }
    let shown = "img-count-primary-turn-2-16-of-31";
    assert!(vcx.debug_bounds(shown).is_some());
}

#[gpui::test]
fn closing_the_last_part_of_a_chat_keeps_its_header_under_the_pointer(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let png = sage_workbench_store::encode_bgra_png(8, 8, &[90; 8 * 8 * 4]).unwrap();
    let picture = ItemContent::Image {
        media_type: ImageMediaType::Png,
        data_url: words(&format!("data:image/png;base64,{}", STANDARD.encode(png))),
        source: ImageSource::Agent,
    };
    let text = says(
        TextRole::Assistant,
        &"Notes about persistence.\n\n".repeat(60),
    );
    let turns = [(2, picture), (1, text)]
        .map(|(at, content)| turn(&page, at, TurnState::Completed, vec![(None, content)]));
    page.turns = BoundedVec::new("turns", turns.to_vec()).unwrap();
    let (_, vcx) = show_chat(cx, rt, page);
    let header = |vcx: &mut VisualTestContext| {
        vcx.debug_bounds("img-count-primary-turn-2-1-of-1")
            .expect("the header of the pictures")
            .center()
    };
    let is_open =
        |vcx: &mut VisualTestContext| vcx.debug_bounds("img-thumb-primary-turn-2-0").is_some();
    let at_first = header(vcx);
    for open in [false, true, false] {
        vcx.simulate_click(at_first, Modifiers::none());
        settle(vcx);
        assert_eq!((header(vcx), is_open(vcx)), (at_first, open));
    }
    wheel(vcx, 1_000.0);
    settle(vcx);
    wheel(vcx, -1_000.0);
    settle(vcx);
    let at_the_end = header(vcx).y;
    assert!(at_the_end > at_first.y + px(20.0), "the room is gone");
}

#[gpui::test]
fn a_second_click_on_an_answer_does_nothing(cx: &mut TestAppContext) {
    for answer in [PermissionDecision::AllowOnce, PermissionDecision::DENY] {
        let codex = FakeCodex::install();
        let rt = codex.open_runtime();
        let (project, chat) = codex.chat_that_is_asked(&rt, "asks");
        let page = rt.load_chat_page(&project, &chat).unwrap();
        let target = (page.turns.as_slice().iter())
            .flat_map(|turn| turn.items.as_slice())
            .find_map(PermissionTarget::from_item)
            .unwrap();
        let (state, vcx) = show_chat(cx, rt.clone(), page);
        let click = |vcx: &mut VisualTestContext| {
            state.update(vcx, |s, cx| {
                s.answer_request(&target, answer.clone(), None, cx)
            })
        };
        let first = RefCell::new(click(vcx).unwrap());
        settle_while(vcx, "the answer arrives", || {
            first.borrow_mut().try_recv() != Ok(true)
        });
        assert!(click(vcx).is_none());
        settle(vcx);
        state.read_with(vcx, |s, _| assert!(s.toasts.is_empty(), "{answer:?}"));
    }
}

#[gpui::test]
fn starting_an_approved_plan_ends_plan_mode_for_the_chat(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let mut target = (page.turns.as_slice().iter())
        .flat_map(|turn| turn.items.as_slice())
        .find_map(PermissionTarget::from_item)
        .unwrap();
    target.is_plan_approval = true;
    let (state, vcx) = show_chat(cx, rt.clone(), page);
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
        s.answer_request(&target, PermissionDecision::AllowOnce, None, cx);
    });
    settle_while(vcx, "the saved switch goes off", || {
        !rt.settings().planning_chat_ids().unwrap().is_empty()
    });
    state.read_with(vcx, |s, _| {
        assert_ne!(s.composer_plan_modes.get(&chat), Some(&true));
        assert_eq!(s.selection_for_chat(&chat).access_mode, Some(M::Ask));
    });
}

#[gpui::test]
fn a_codex_plan_changes_nothing_until_its_button_sends_it_once(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_with_one_turn(&rt);
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let mut events = rt.subscribe_runtime_events();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    let mut wait_for_turns = |vcx: &mut VisualTestContext, turns| {
        codex.wait_turn_complete(&rt, &project, &chat, turns);
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.read_with(vcx, |s, _| {
            s.is_chat_busy(&chat) || s.chat_pages[&chat].page.turns.as_slice().len() < turns
        }) {
            assert!(Instant::now() < deadline, "the window shows turn {turns}");
            while let Ok(event) = events.try_recv() {
                state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
            }
            settle(vcx);
            std::thread::sleep(Duration::from_millis(20));
        }
        settle(vcx);
    };
    let button = |vcx: &mut VisualTestContext| {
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
    vcx.simulate_click(at, Modifiers::default());
    vcx.simulate_click(at, Modifiers::default());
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
}

#[gpui::test]
fn stopping_an_open_question_leaves_no_retry_under_its_submit_button(cx: &mut TestAppContext) {
    let codex = FakeCodex::install();
    let rt = codex.open_runtime();
    let (project, chat) = codex.chat_that_is_asked(&rt, "asks_question");
    let page = rt.load_chat_page(&project, &chat).unwrap();
    let turn = &page.turns.as_slice()[0];
    let submit = "q-submit-primary";
    let retry: &'static str = format!("err-retry-primary-{}", turn.id.as_str()).leak();
    let (state, vcx) = show_chat(cx, rt.clone(), page);
    let submit = vcx.debug_bounds(submit).expect(submit);

    state.update(vcx, |s, cx| s.cancel_active_send_or_turn(&chat, cx));
    wait_while("the turn stopped", || {
        !latest_turn(&rt, &project, &chat).state.is_terminal()
    });
    let stopped = rt.load_chat_page(&project, &chat).unwrap();
    update_turns(&state, vcx, stopped.turns.as_slice().to_vec());
    let retry = vcx.debug_bounds(retry).expect(retry);
    assert!(retry.right() < submit.left(), "{retry:?} under {submit:?}");
}

#[test]
fn your_own_messages_are_readable_in_every_palette() {
    let luminance = |color: Hsla| {
        let color = color.to_rgb();
        let linear = |c: f32| match c {
            c if c <= 0.04045 => c / 12.92,
            c => ((c + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    for palette in [
        SagePalette::linear_charcoal(),
        SagePalette::original_dark(),
        SagePalette::light(),
    ] {
        let message = luminance(palette.card.blend(palette.accent_surface)) + 0.05;
        for text in [palette.text_primary, palette.text_secondary] {
            let text = luminance(text) + 0.05;
            assert!(text.max(message) / text.min(message) >= 4.5);
        }
    }
}

#[gpui::test]
fn code_wraps_in_its_box_while_drawings_and_tables_scroll_sideways(cx: &mut TestAppContext) {
    use gpui::{
        InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
        StatefulInteractiveElement as _, Styled as _, div,
    };
    use sage_gpui_chat::agent::selectable_md::{
        ActiveSelectionScope, ChatScopeSlot, SelectableMarkdown, SelectionScope,
    };
    use sage_gpui_diagrams::mermaid::{MarkdownSegment, split_mermaid_blocks};

    const SCOPE: SelectionScope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    struct Boxes(Vec<(&'static str, String, bool)>, gpui::ScrollHandle);
    impl gpui::Render for Boxes {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .id("pane")
                .track_scroll(&self.1)
                .w(px(360.0))
                .children(self.0.iter().map(|(name, text, keep)| {
                    let view =
                        SelectableMarkdown::new(*name, text.clone(), SCOPE).keep_lines(*keep);
                    let view = if *name == "narrow" {
                        view.reveal_in(self.1.clone())
                    } else {
                        view
                    };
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
        ("fitted", fitted.clone(), false),
        ("narrow", fitted, false),
    ];
    let (_, vcx) = cx.add_window_view(|window, cx| {
        gpui_component::Root::new(
            cx.new(|_| Boxes(boxes, gpui::ScrollHandle::new())),
            window,
            cx,
        )
    });
    draw(vcx);
    let bounds = ["short", "long", "drawing", "table", "fitted", "narrow"]
        .map(|name| vcx.debug_bounds(name).unwrap());
    let [short, long, drawing, table, fitted, narrow] = bounds;
    assert!(
        narrow.size.height < fitted.size.height - px(40.0),
        "{narrow:?} {fitted:?}"
    );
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

#[gpui::test]
fn the_chat_scrolls_to_the_message_button_the_keyboard_reaches(cx: &mut TestAppContext) {
    let (_folder, rt, mut page) = empty_chat();
    let prompt = ItemContent::UserPrompt {
        text: words("count"),
    };
    let answer = says(TextRole::Assistant, &"A line.\n\n".repeat(200));
    let items = vec![(None, prompt), (None, answer)];
    let turns = vec![turn(&page, 1, TurnState::Completed, items)];
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let (_state, vcx) = show_chat(cx, rt, page);
    let prompt_is_shown = |vcx: &mut gpui::VisualTestContext| {
        let prompt = vcx
            .debug_bounds("user-prompt-primary-item-1-0")
            .expect("prompt");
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
}
