//! Black-box GPUI contracts for Settings toast isolation (`PR05-PRE-1`), clean Overview toggles,
//! Overview `Artifacts` purity (`PR06d-R1-O7`), `946 px` narrow viewport layout (`PR04b-OBS-1`),
//! and the Order-3 Chat / Composer / Overview lifecycle across Claude, Codex, Pi, and Antigravity/ACP.
//!
//! Contracts locked in:
//! 1. Clicking a toast body, a toast `X` dismiss button, or the archive-undo toast `X` while
//!    `SettingsModal` (or `CommandPalette`) is open never dismisses the modal; clicking the
//!    dimmed backdrop outside both modal and toast still dismisses the modal (`PR05-PRE-1`).
//! 2. Overview `Artifacts` lists ONLY real artifacts (never inflating the section with a trailing
//!    `"N Changed Files"` row, `PR06d-R1-O7`); both Titlebar and narrow chat-header Overview
//!    toggle icons render clean with no numeric badge; at `946 px` with Overview open (docked or
//!    floating), transcript rows and composer remain visible inside the viewport (`PR04b-OBS-1`).
//! 3. Across Claude, Codex, Pi, and Antigravity/ACP fixtures separately: thinking-only turns and
//!    foreground `Read` calls report `0` Overview work units; streaming `Plan` + `Subagent` +
//!    `Artifact` update Overview before completion with no plan above composer; empty Thoughts are
//!    static while summarized Thoughts toggle; cancelled turns mark unfinished tasks `"Stopped"`
//!    with `Proceed` hidden until a clean resume turn completes; drafts and Overview state stay
//!    strictly isolated across chat switches.

use std::path::PathBuf;

use gpui::{
    AppContext as _, IntoElement, Modifiers, ParentElement as _, Styled as _, TestAppContext,
    VisualTestContext, div, point, px, size,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageRootId,
    SageTurnId,
};
use sage_acp_protocol::intent::{SafeResourceLocation, SafeResourceRef};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState, TurnTerminalReason};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, PlanEntry, PlanEntryState, TextRole, ToolPresentation,
    TurnProjection, TurnTerminalReasonProjection,
};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::{WorkbenchView, format_overview_tasks_pill, overview_unit_count};
use sage_gpui::state::{ActiveOverlay, ArchivedUndo, LoadedChat, WorkbenchState};
use sage_ui_model::ChatViewModelCache;

struct Host(gpui::Entity<WorkbenchView>);

impl gpui::Render for Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn click_sel(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    vcx.simulate_click(b.center(), Modifiers::default());
    settle(vcx);
}

struct Bench<'a> {
    base: PathBuf,
    rt: BackendRuntime,
    state: gpui::Entity<WorkbenchState>,
    project_id: String,
    chat_a: String,
    chat_b: String,
    vcx: &'a mut VisualTestContext,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        self.rt.shutdown_background_workers();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn open_bench(cx: &mut TestAppContext, w: f32) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-order3-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = proj.id.clone();
    let chat_a = rt.create_chat(&proj.id).unwrap();
    let chat_b = rt.create_chat(&proj.id).unwrap();
    let (st_rt, st_chat) = (rt.clone(), chat_a.clone());
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(st_rt);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(proj);
        s.sidebar_collapsed = true;
        s.transcript_display.tool_turn_display = sage_workbench_store::ToolTurnDisplay::Grouped;
        s.transcript_display.auto_expand_reasoning = false;
        s.transcript_display.collapse_completed_tool_turns = false;
        s.select_chat(st_chat, cx);
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    vcx.simulate_resize(size(px(w), px(760.0)));
    settle(vcx);
    Bench {
        base,
        rt,
        state,
        project_id,
        chat_a,
        chat_b,
        vcx,
    }
}

fn project_chat_turn(
    bench: &mut Bench<'_>,
    chat_id: &str,
    turn_id: &str,
    state: TurnState,
    terminal_reason: Option<TurnTerminalReasonProjection>,
    items: Vec<(String, ItemLifecycle, Option<ToolState>, ItemContent)>,
) {
    let mut page = bench.rt.load_chat_page(&bench.project_id, chat_id).unwrap();
    let sid = SageAgentSessionId::parse(format!("sess-{turn_id}")).unwrap();
    let tid = SageTurnId::parse(turn_id).unwrap();
    let done = state != TurnState::Running;
    let built: Vec<ItemProjection> = items
        .into_iter()
        .enumerate()
        .map(
            |(i, (iid, lifecycle, tool_state, content))| ItemProjection {
                id: SageItemId::parse(iid).unwrap(),
                project_id: page.project_id.clone(),
                chat_id: page.chat_id.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: i as u64 + 1,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle,
                tool_state,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1_000,
                updated_at: 4_000,
                terminal_at: (lifecycle == ItemLifecycle::Completed).then_some(4_000),
                content,
            },
        )
        .collect();
    let turn = TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid,
        session_id: sid,
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1_000,
        updated_at: 4_000,
        terminal_at: done.then_some(4_000),
        usage: None,
        terminal_reason,
        items: BoundedVec::new("items", built).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    let cid = chat_id.to_owned();
    bench.state.update(bench.vcx, |s, cx| {
        s.chat_pages.insert(cid, LoadedChat { page, cache, view });
        cx.notify();
    });
    settle(bench.vcx);
}

#[gpui::test]
fn pr05_pre_1_toast_interaction_and_dismiss_never_close_modal_overlay(cx: &mut TestAppContext) {
    let bench = open_bench(cx, 1280.0);
    for overlay in [ActiveOverlay::SettingsModal, ActiveOverlay::CommandPalette] {
        let toast_id = bench.state.update(bench.vcx, |s, cx| {
            s.overlay = Some(overlay);
            s.push_toast("Saved harness settings", false);
            s.undo_archive = Some(ArchivedUndo {
                project_id: bench.project_id.clone(),
                chat_id: bench.chat_b.clone(),
                title: "Archived chat".into(),
            });
            let id = s.toasts.last().unwrap().id;
            cx.notify();
            id
        });
        settle(bench.vcx);

        let card_sel: &'static str = Box::leak(format!("toast-card-{toast_id}").into_boxed_str());
        let dismiss_sel: &'static str =
            Box::leak(format!("toast-dismiss-{toast_id}").into_boxed_str());

        // Clicking toast body must not close the modal or dismiss the toast.
        click_sel(bench.vcx, card_sel);
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay),
            "clicking toast card must keep {overlay:?} open"
        );
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.toasts.len()),
            1,
            "clicking toast card body leaves toast visible"
        );

        // Clicking toast X dismisses only the toast and keeps the modal open.
        click_sel(bench.vcx, dismiss_sel);
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay),
            "clicking toast X must keep {overlay:?} open"
        );
        assert!(
            bench.state.read_with(bench.vcx, |s, _| s.toasts.is_empty()),
            "toast dismissed by X"
        );

        // Clicking undo-archive toast X also keeps the modal open.
        click_sel(bench.vcx, "toast-undo-archive-dismiss");
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay),
            "clicking archive-undo toast X must keep {overlay:?} open"
        );
        assert!(
            bench
                .state
                .read_with(bench.vcx, |s, _| s.undo_archive.is_none()),
            "archive-undo toast dismissed"
        );

        // Clicking the backdrop outside modal and toast stack still dismisses the modal.
        bench
            .vcx
            .simulate_click(point(px(12.0), px(12.0)), Modifiers::default());
        settle(bench.vcx);
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            None,
            "clicking backdrop outside modal still closes {overlay:?}"
        );
    }
}

#[gpui::test]
fn overview_artifacts_purity_clean_toggles_and_946px_narrow_paint(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx, 1280.0);

    // 1. PR06d-R1-O7: Changed files alone must NOT fabricate an Artifacts section row (`ov-art-0`).
    let edited = |rel: &str| ItemContent::ToolCall {
        presentation: ToolPresentation::Edit {
            label: SafeText::new("lbl", format!("Edited {rel}")).unwrap(),
            resources: BoundedVec::new(
                "res",
                vec![SafeResourceLocation::Resource {
                    resource: SafeResourceRef {
                        root_id: SageRootId::parse("root-a").unwrap(),
                        relative_path: SafeText::new("rel", rel).unwrap(),
                    },
                }],
            )
            .unwrap(),
            additions: Some(4),
            deletions: Some(1),
            preview_hunk: None,
        },
        input_summary: None,
        output_summary: None,
    };
    let chat_a = bench.chat_a.clone();
    project_chat_turn(
        &mut bench,
        &chat_a,
        "t-o7-edit",
        TurnState::Completed,
        None,
        vec![
            (
                "i-u".into(),
                ItemLifecycle::Completed,
                None,
                ItemContent::UserPrompt {
                    text: SafeText::new("u", "Update files").unwrap(),
                },
            ),
            (
                "i-e1".into(),
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                edited("src/a.rs"),
            ),
            (
                "i-e2".into(),
                ItemLifecycle::Completed,
                Some(ToolState::Completed),
                edited("src/b.rs"),
            ),
        ],
    );
    assert!(bench.vcx.debug_bounds("overview-panel").is_some());
    assert!(
        bench.vcx.debug_bounds("ov-art-0").is_none(),
        "changed files alone must not appear inside Overview Artifacts"
    );

    // Adding 2 real artifacts renders ONLY ov-art-0 and ov-art-1 (never ov-art-2 for Changed Files).
    for (id, kind, content, now_ms) in [
        ("art-1", ArtifactKind::Markdown, "# One", 1_000),
        (
            "art-2",
            ArtifactKind::Html,
            "<html><body>Two</body></html>",
            2_000,
        ),
    ] {
        bench
            .rt
            .upsert_chat_artifact(&CreateArtifactInput {
                id: id.into(),
                project_id: bench.project_id.clone(),
                chat_id: chat_a.clone(),
                turn_id: None,
                title: id.into(),
                kind,
                language: None,
                summary: String::new(),
                content: content.into(),
                actionable: false,
                now_ms,
            })
            .unwrap();
    }
    let ev = BackendEvent::ArtifactsChanged {
        project_id: bench.project_id.clone(),
        chat_id: chat_a.clone(),
    };
    bench.state.update(bench.vcx, |s, cx| {
        s.handle_backend_event(ev, cx);
        s.right_pane_open = false;
        cx.notify();
    });
    settle(bench.vcx);
    assert!(bench.vcx.debug_bounds("ov-art-0").is_some());
    assert!(bench.vcx.debug_bounds("ov-art-1").is_some());
    assert!(
        bench.vcx.debug_bounds("ov-art-2").is_none(),
        "Artifacts section must not include trailing Changed Files row"
    );
    assert_eq!(
        bench
            .state
            .read_with(bench.vcx, |s, _| overview_unit_count(s)),
        4,
        "2 artifacts + 2 changed files tracked in OverviewModel"
    );

    // 2. Owner directive: Titlebar Overview toggle stays clean (no badge overlay) and toggles Overview.
    let tb_ov = bench
        .vcx
        .debug_bounds("titlebar-overview")
        .expect("titlebar overview toggle");
    assert!(
        f32::from(tb_ov.size.width) > 0.0 && f32::from(tb_ov.size.height) > 0.0,
        "titlebar overview toggle is painted: {:?}",
        tb_ov.size
    );
    assert!(
        bench.vcx.debug_bounds("titlebar-overview-badge").is_none(),
        "titlebar overview icon must not render a numeric updates badge"
    );
    click_sel(bench.vcx, "titlebar-overview");
    assert!(
        !bench.state.read_with(bench.vcx, |s, _| s.overview_open),
        "clicking titlebar overview toggle closes Overview"
    );
    click_sel(bench.vcx, "titlebar-overview");
    assert!(
        bench.state.read_with(bench.vcx, |s, _| s.overview_open),
        "clicking titlebar overview toggle reopens Overview"
    );

    // 3. PR04b-OBS-1: At 946 px width, both docked (sidebar collapsed) and floating popover
    //    (sidebar expanded) keep transcript rows and composer painted inside the viewport.
    bench.vcx.simulate_resize(size(px(946.0), px(760.0)));
    settle(bench.vcx);
    let pane_docked = bench
        .vcx
        .debug_bounds("chat-pane-primary")
        .expect("chat pane at 946px docked");
    let turn_docked = bench
        .vcx
        .debug_bounds("turn-row-t-o7-edit")
        .expect("transcript row visible at 946px docked");
    let ov_docked = bench
        .vcx
        .debug_bounds("overview-panel")
        .expect("docked overview at 946px with sidebar collapsed");
    assert!(f32::from(turn_docked.size.height) > 20.0);
    assert!(f32::from(ov_docked.size.width) <= 270.0);
    assert!(f32::from(pane_docked.size.width) >= 800.0);

    // Expand sidebar at 946 px -> Overview collapses to clean header toggle; opening floating
    // popover keeps transcript row visible beneath it (never blank).
    bench.state.update(bench.vcx, |s, cx| {
        s.sidebar_collapsed = false;
        cx.notify();
    });
    settle(bench.vcx);
    assert!(bench.vcx.debug_bounds("overview-panel").is_none());
    assert!(bench.vcx.debug_bounds("hdr-overview-primary").is_some());
    click_sel(bench.vcx, "hdr-overview-primary");
    let ov_float = bench
        .vcx
        .debug_bounds("overview-panel")
        .expect("floating overview popover at 946px");
    let turn_float = bench
        .vcx
        .debug_bounds("turn-row-t-o7-edit")
        .expect("transcript row must remain painted beneath floating overview at 946px");
    assert!(f32::from(ov_float.size.width) <= 270.0);
    assert!(f32::from(turn_float.size.width) >= 500.0 && f32::from(turn_float.size.height) > 20.0);
}

fn test_harness(id: &str, name: &str, binding: &str, brand: HarnessBrand) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: "available".into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(binding.into()),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.0.0".into()),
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

#[gpui::test]
fn order3_four_harness_lifecycle_thoughts_cancel_resume_and_draft_isolation(
    cx: &mut TestAppContext,
) {
    let mut bench = open_bench(cx, 1280.0);
    let harnesses = vec![
        test_harness(
            "claude-code",
            "Claude Code",
            "claude-code-sdk",
            HarnessBrand::Claude,
        ),
        test_harness("codex", "Codex", "codex-app-server", HarnessBrand::Codex),
        test_harness("pi", "Pi", "pi-rpc", HarnessBrand::Pi),
        test_harness(
            "antigravity",
            "Antigravity",
            "antigravity-acp",
            HarnessBrand::Antigravity,
        ),
    ];
    let chat_b = bench.chat_b.clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.harnesses = harnesses;
        s.composer_drafts
            .insert(chat_b.clone(), "Draft for B".into());
        cx.notify();
    });
    settle(bench.vcx);

    let step = |label: &str, state| PlanEntry {
        label: SafeText::new("planStep", label).unwrap(),
        state,
    };

    // Exercise all four harnesses separately through the real WorkbenchView + OverviewModel seam.
    for (idx, hid) in ["claude-code", "codex", "pi", "antigravity"]
        .iter()
        .enumerate()
    {
        let chat_h = bench.rt.create_chat(&bench.project_id).unwrap();
        let draft_h = format!("Draft for {hid}");
        bench.state.update(bench.vcx, |s, cx| {
            s.selected_harness_id = Some((*hid).into());
            s.composer_drafts.insert(chat_h.clone(), draft_h.clone());
            s.select_chat(chat_h.clone(), cx);
        });
        settle(bench.vcx);

        // 1. Fresh streaming thinking turn + foreground Read tool -> 0 Overview units (no phantom badge).
        let read_tool = ItemContent::ToolCall {
            presentation: ToolPresentation::Read {
                label: SafeText::new("r", "Read README.md").unwrap(),
                resources: BoundedVec::default(),
                line_start: None,
                line_end: None,
            },
            input_summary: None,
            output_summary: None,
        };
        project_chat_turn(
            &mut bench,
            &chat_h,
            &format!("t-h{idx}-think"),
            TurnState::Running,
            None,
            vec![
                (
                    format!("i-h{idx}-th-empty"),
                    ItemLifecycle::Completed,
                    None,
                    ItemContent::ThoughtSummary {
                        summary: SafeText::new("th", "   \n  ").unwrap(),
                        duration_ms: Some(1_000),
                        estimated_tokens: None,
                    },
                ),
                (
                    format!("i-h{idx}-th-full"),
                    ItemLifecycle::Completed,
                    None,
                    ItemContent::ThoughtSummary {
                        summary: SafeText::new("th", format!("Reasoning for {hid}")).unwrap(),
                        duration_ms: Some(2_000),
                        estimated_tokens: None,
                    },
                ),
                (
                    format!("i-h{idx}-read"),
                    ItemLifecycle::Completed,
                    Some(ToolState::Completed),
                    read_tool,
                ),
            ],
        );
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            0,
            "{hid}: thinking + foreground Read must yield 0 Overview units"
        );
        // Empty thought has no chevron; summarized thought toggles open on click.
        let empty_chev: &'static str =
            Box::leak(format!("primary-t-i-h{idx}-th-empty-chevron").into_boxed_str());
        let full_row: &'static str =
            Box::leak(format!("primary-t-i-h{idx}-th-full").into_boxed_str());
        let full_chev: &'static str =
            Box::leak(format!("primary-t-i-h{idx}-th-full-chevron").into_boxed_str());
        let full_body: &'static str =
            Box::leak(format!("thought-md-primary-i-h{idx}-th-full-body").into_boxed_str());
        assert!(
            bench.vcx.debug_bounds(empty_chev).is_none(),
            "{hid}: empty thought static"
        );
        assert!(
            bench.vcx.debug_bounds(full_chev).is_some(),
            "{hid}: full thought has chevron"
        );
        click_sel(bench.vcx, full_row);
        assert!(
            bench.vcx.debug_bounds(full_body).is_some(),
            "{hid}: full thought expands"
        );

        // 2. Real-time streaming work BEFORE completion: Plan (2 open steps) + running Subagent -> 3 units.
        let plan_entries = vec![
            step("Inspect", PlanEntryState::Completed),
            step("Implement", PlanEntryState::InProgress),
            step("Verify", PlanEntryState::Pending),
        ];
        let plan_item = ItemContent::Plan {
            entries: BoundedVec::new("planEntries", plan_entries.clone()).unwrap(),
            markdown: None,
        };
        let sub_item = ItemContent::Collaboration {
            activity_id: None,
            label: SafeText::new("lbl", "Subagent").unwrap(),
            summary: SafeText::new("sum", "Auditing seam").unwrap(),
            receiver_labels: BoundedVec::new("recv", vec![SafeText::new("r", "Reviewer").unwrap()])
                .unwrap(),
            operation: None,
            agent_key: Some(SafeText::new("ak", format!("child-{idx}")).unwrap()),
            agent_keys: BoundedVec::default(),
            agent_states: BoundedVec::default(),
            untimed_agents: Vec::new(),
            current_agents: Vec::new(),
            model: None,
            reasoning_effort: None,
        };
        let stream_text = ItemContent::Text {
            role: TextRole::Assistant,
            text: SafeText::new("txt", format!("Long streaming output chunk for {hid}..."))
                .unwrap(),
            phase: None,
        };
        project_chat_turn(
            &mut bench,
            &chat_h,
            &format!("t-h{idx}-stream"),
            TurnState::Running,
            None,
            vec![
                (
                    format!("i-h{idx}-plan"),
                    ItemLifecycle::Streaming,
                    None,
                    plan_item.clone(),
                ),
                (
                    format!("i-h{idx}-sub"),
                    ItemLifecycle::Streaming,
                    None,
                    sub_item,
                ),
                (
                    format!("i-h{idx}-txt"),
                    ItemLifecycle::Streaming,
                    None,
                    stream_text,
                ),
            ],
        );
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            3,
            "{hid}: 2 open plan steps + 1 running subagent visible before completion"
        );
        assert_eq!(format_overview_tasks_pill(&plan_entries, false), "2 of 3");
        assert!(
            bench.vcx.debug_bounds("ov-plan-proceed").is_none(),
            "{hid}: Proceed hidden while turn is running"
        );

        // 3. Cross-chat isolation + draft preservation: persist a real Chat H artifact, switch H -> B -> H.
        bench
            .rt
            .upsert_chat_artifact(&CreateArtifactInput {
                id: format!("art-h{idx}"),
                project_id: bench.project_id.clone(),
                chat_id: chat_h.clone(),
                turn_id: None,
                title: "Plan".into(),
                kind: ArtifactKind::Markdown,
                language: None,
                summary: String::new(),
                content: "# Plan".into(),
                actionable: false,
                now_ms: 100 + idx as i64,
            })
            .unwrap();
        let art_ev = BackendEvent::ArtifactsChanged {
            project_id: bench.project_id.clone(),
            chat_id: chat_h.clone(),
        };
        bench.state.update(bench.vcx, |s, cx| {
            s.handle_backend_event(art_ev, cx);
            s.right_pane_open = false;
            cx.notify();
        });
        settle(bench.vcx);
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            4,
            "{hid}: 2 open plan steps + 1 running subagent + 1 persisted artifact on active chat"
        );
        bench
            .state
            .update(bench.vcx, |s, cx| s.select_chat(chat_b.clone(), cx));
        settle(bench.vcx);
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            0,
            "{hid}: switching to fresh Chat B must isolate Overview to 0 units"
        );
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| {
                (
                    s.composer_drafts.get(&chat_h).cloned(),
                    s.composer_drafts.get(&chat_b).cloned(),
                )
            }),
            (Some(draft_h), Some("Draft for B".into())),
            "{hid}: drafts preserved across chat switch"
        );
        bench
            .state
            .update(bench.vcx, |s, cx| s.select_chat(chat_h.clone(), cx));
        settle(bench.vcx);
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            1,
            "{hid}: returning to active chat restores its persisted Overview artifact from SQLite"
        );

        // 4. Cancellation: unfinished plan marks Stopped, Proceed stays hidden, open steps dropped (only 1 persisted artifact remains).
        let cancelled = TurnTerminalReasonProjection {
            kind: TurnTerminalReason::CancelledByUser,
            message: None,
            remediation: None,
            resets_at_ms: None,
        };
        project_chat_turn(
            &mut bench,
            &chat_h,
            &format!("t-h{idx}-cancel"),
            TurnState::Cancelled,
            Some(cancelled),
            vec![(
                format!("i-h{idx}-plan-c"),
                ItemLifecycle::Completed,
                None,
                plan_item.clone(),
            )],
        );
        assert_eq!(
            format_overview_tasks_pill(&plan_entries, true),
            "1 of 3 · Stopped"
        );
        assert!(
            bench.vcx.debug_bounds("ov-plan-proceed").is_none(),
            "{hid}: Proceed must stay hidden on cancelled turn"
        );
        assert_eq!(
            bench
                .state
                .read_with(bench.vcx, |s, _| overview_unit_count(s)),
            1,
            "{hid}: cancelled turn drops stale open-step count while keeping persisted artifact"
        );

        // 5. Resume / clean completion with remaining step: Proceed renders ONLY inside overview-panel.
        project_chat_turn(
            &mut bench,
            &chat_h,
            &format!("t-h{idx}-resume"),
            TurnState::Completed,
            None,
            vec![(
                format!("i-h{idx}-plan-r"),
                ItemLifecycle::Completed,
                None,
                plan_item,
            )],
        );
        let ov_bounds = bench
            .vcx
            .debug_bounds("overview-panel")
            .expect("overview panel");
        let proceed_bounds = bench
            .vcx
            .debug_bounds("ov-plan-proceed")
            .expect("Proceed in Overview after clean completion");
        assert!(
            ov_bounds.contains(&proceed_bounds.center()),
            "{hid}: Plan Proceed lives strictly inside Overview, never above composer"
        );
    }
}
