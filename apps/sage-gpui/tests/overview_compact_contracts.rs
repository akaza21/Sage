//! Overview and narrow model picker contracts:
//! 1. Overview shares the Agent sidebar with the chats at every width and beside the right pane;
//!    a drag on the line between them moves it and is kept, a click folds Overview, and
//!    `Ctrl+Alt+O` brings back a hidden sidebar. Its rings show only the providers in use.
//!    Artifact rows focus that artifact in the right pane (B3).
//! 2. A finished plan's `Proceed` lives only inside Overview `Tasks` (no plan bar above composer).
//! 3. A narrow composer model picker drills More / Older / Effort in place in one bounded card.
//! 4. Overview Source Control dedupes branches, caps dirty counts at `300+`, says why no repo
//!    is shown, maps GitHub PR state icons/colors/tooltips honestly, and gives actionable `gh` hints.

use gpui::{
    AppContext as _, IntoElement, Modifiers, ParentElement as _, Styled as _, TestAppContext,
    VisualTestContext, div, size,
};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, HarnessTransport, ModelOption};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{RightPaneLens, WorkbenchState};

struct Host(gpui::Entity<WorkbenchView>);

impl gpui::Render for Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector}"));
    vcx.simulate_click(b.center(), Modifiers::default());
    settle(vcx);
}

struct Bench<'a> {
    rt: BackendRuntime,
    state: gpui::Entity<WorkbenchState>,
    project_id: String,
    chat: String,
    vcx: &'a mut VisualTestContext,
}

fn open_workbench(cx: &mut TestAppContext, w: f32) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-pr06d-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = proj.id.clone();
    let chat = rt.create_chat(&proj.id).unwrap();
    let (st_rt, st_chat) = (rt.clone(), chat.clone());
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(st_rt);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(proj);
        s.sidebar_collapsed = true;
        s.select_chat(st_chat, cx);
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    vcx.simulate_resize(size(gpui::px(w), gpui::px(760.0)));
    settle(vcx);
    Bench {
        rt,
        state,
        project_id,
        chat,
        vcx,
    }
}

#[gpui::test]
fn overview_stays_at_every_width_and_its_artifact_rows_focus(cx: &mut TestAppContext) {
    let Bench {
        rt,
        state,
        project_id,
        chat,
        vcx,
    } = open_workbench(cx, 1280.0);
    state.update(vcx, |s, cx| {
        s.sidebar_collapsed = false;
        cx.notify();
    });
    settle(vcx);
    // Artifacts landing update the badge live: an older HTML page and a newer Markdown spec.
    for (id, kind, content, now_ms) in [
        (
            "art-page",
            ArtifactKind::Html,
            "<html><body>Page</body></html>",
            1_000,
        ),
        ("art-spec", ArtifactKind::Markdown, "# Spec", 2_000),
    ] {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: id.into(),
            project_id: project_id.clone(),
            chat_id: chat.clone(),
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
    let event = BackendEvent::ArtifactsChanged {
        project_id,
        chat_id: chat,
    };
    state.update(vcx, |s, cx| s.handle_backend_event(event, cx));
    settle(vcx);
    const PAGE_LIVE: &str = "rp-art-v-art-page-html-live";
    assert!(
        vcx.debug_bounds(PAGE_LIVE).is_none(),
        "newest artifact shown first"
    );

    assert!(state.read_with(vcx, |s, _| s.right_pane_open));
    assert!(vcx.debug_bounds("overview-panel").is_some());
    vcx.simulate_resize(size(gpui::px(640.0), gpui::px(760.0)));
    settle(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_some());
    vcx.simulate_resize(size(gpui::px(1280.0), gpui::px(760.0)));
    settle(vcx);

    // B3: an Artifact row switches the right pane to that artifact, not just the lens.
    let page_row = state.read_with(vcx, |s, _| {
        let catalog = s.active_chat_artifact_catalog();
        catalog.iter().position(|a| a.id == "art-page").unwrap()
    });
    let row: &'static str = Box::leak(format!("ov-art-{page_row}").into_boxed_str());
    click(vcx, row);
    assert!(state.read_with(vcx, |s, _| s.right_pane_open
        && s.right_pane_lens == RightPaneLens::Artifacts));
    assert!(
        vcx.debug_bounds(PAGE_LIVE).is_some(),
        "clicked artifact is shown"
    );
}

/// Swaps the chat's projected page for one `turn` holding `items` (newest turn first).
fn project_turn(
    bench: &mut Bench<'_>,
    state: sage_acp_protocol::lifecycle::TurnState,
    items: Vec<sage_acp_store::ItemContent>,
) {
    use sage_acp_protocol::contract::{
        BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageItemId, SageTurnId,
    };
    use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
    use sage_acp_store::{ItemOrigin, ItemProjection, TurnProjection};
    use sage_gpui::state::LoadedChat;
    use sage_ui_model::ChatViewModelCache;

    let mut page = bench
        .rt
        .load_chat_page(&bench.project_id, &bench.chat)
        .unwrap();
    let sid = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let tid = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let done = state != TurnState::Running;
    let items = items
        .into_iter()
        .enumerate()
        .map(|(i, content)| ItemProjection {
            id: SageItemId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
            project_id: page.project_id.clone(),
            chat_id: page.chat_id.clone(),
            session_id: sid.clone(),
            turn_id: tid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: i as u64 + 1,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 10,
            updated_at: 20,
            terminal_at: Some(20),
            content,
        })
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
        created_at: 10,
        updated_at: 20,
        terminal_at: done.then_some(20),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::new("acts", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("ops", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    let chat = bench.chat.clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.chat_pages.insert(chat, LoadedChat { page, cache, view });
        cx.notify();
    });
    settle(bench.vcx);
}

#[gpui::test]
fn plan_proceed_lives_only_in_overview(cx: &mut TestAppContext) {
    use sage_acp_protocol::contract::{BoundedVec, SafeText};
    use sage_acp_protocol::lifecycle::TurnState;
    use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState};

    let mut bench = open_workbench(cx, 1280.0);
    bench.state.update(bench.vcx, |s, cx| s.show_overview(cx));
    // A new turn that is only thinking renders no plan Proceed action.
    project_turn(&mut bench, TurnState::Running, Vec::new());
    assert!(bench.vcx.debug_bounds("ov-plan-proceed").is_none());

    // A finished turn whose plan still has an open step offers Proceed inside Overview only.
    let step = |label: &str, state| PlanEntry {
        label: SafeText::new("planStep", label).unwrap(),
        state,
    };
    let plan = ItemContent::Plan {
        entries: BoundedVec::new(
            "planEntries",
            vec![
                step("Inspect", PlanEntryState::Completed),
                step("Edit", PlanEntryState::Pending),
            ],
        )
        .unwrap(),
        markdown: None,
    };
    project_turn(&mut bench, TurnState::Completed, vec![plan]);
    let vcx = &mut *bench.vcx;
    let panel = vcx.debug_bounds("overview-panel").expect("Overview");
    let proceed = vcx
        .debug_bounds("ov-plan-proceed")
        .expect("Proceed in Overview");
    assert!(
        panel.contains(&proceed.center()),
        "Proceed sits inside Overview Tasks"
    );
}

#[gpui::test]
fn the_line_above_overview_drags_folds_and_survives_a_restart(cx: &mut TestAppContext) {
    let Bench { rt, state, vcx, .. } = open_workbench(cx, 1280.0);
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    assert!(!state.read_with(vcx, |s, _| s.sidebar_collapsed));
    let height = |vcx: &mut VisualTestContext| {
        f32::from(vcx.debug_bounds("overview-panel").unwrap().size.height)
    };
    let half = height(vcx);

    let start = vcx
        .debug_bounds("splitter-agent-overview")
        .unwrap()
        .center();
    let end = start + gpui::point(gpui::px(0.0), gpui::px(-100.0));
    vcx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::default());
    for at in [start + gpui::point(gpui::px(0.0), gpui::px(-10.0)), end] {
        vcx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::default());
        settle(vcx);
    }
    vcx.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::default());
    settle(vcx);
    let dragged = height(vcx);
    assert!((dragged - half - 100.0).abs() <= 2.0, "{half} -> {dragged}");
    state.read_with(vcx, |s, _| s.flush_layout_persistence());
    let saved = rt.settings().workbench_layout().unwrap().unwrap();
    let shown = state.read_with(vcx, |s, _| s.agent_overview_percent);
    assert_eq!(saved.agent_overview_percent, Some(f64::from(shown.round())));

    click(vcx, "splitter-agent-overview");
    assert!(vcx.debug_bounds("overview-panel").is_none());
    click(vcx, "overview-heading");
    assert!((height(vcx) - dragged).abs() <= 1.0);

    vcx.update(|window, cx| window.focus_prev(cx));
    vcx.simulate_keystrokes("down");
    settle(vcx);
    let lowered = height(vcx);
    assert!(lowered < dragged - 20.0, "{dragged} -> {lowered}");
    vcx.simulate_keystrokes("up");
    settle(vcx);
    assert!((height(vcx) - dragged).abs() <= 1.0);
    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    settle(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_none());
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_some());
}

#[gpui::test]
fn overview_shows_the_usage_of_the_providers_in_use(cx: &mut TestAppContext) {
    use sage_acp_service::{HarnessQuotaDto, ProviderUsageSummaryDto, QuotaWindowDto};
    use sage_domain::harness::HarnessBrand;

    let Bench { state, vcx, .. } = open_workbench(cx, 1280.0);
    let branded = |id: &str, brand| HarnessDefinition {
        brand: Some(brand),
        ..harness(id)
    };
    state.update(vcx, |s, cx| {
        s.sidebar_collapsed = false;
        s.harnesses = vec![
            branded("claude", HarnessBrand::Claude),
            branded("codex", HarnessBrand::Codex),
        ];
        s.selected_harness_id = Some("claude".into());
        s.provider_usage = Some(ProviderUsageSummaryDto {
            quotas: vec![HarnessQuotaDto {
                harness_id: "claude".into(),
                plan: None,
                limit_reached: false,
                remaining_credits: None,
                updated_at_ms: 0,
                windows: vec![QuotaWindowDto {
                    label: None,
                    window_minutes: 300,
                    used_percent: 38.0,
                    resets_at_ms: None,
                    updated_at_ms: 0,
                }],
            }],
            providers: Vec::new(),
            updated_at_ms: 0,
        });
        cx.notify();
    });
    settle(vcx);
    assert!(vcx.debug_bounds("overview-usage-Codex").is_none());
    click(vcx, "overview-usage-Claude");
    let card = vcx.debug_bounds("surface-pop-usage-Claude").expect("card");
    let panel = vcx.debug_bounds("overview-panel").unwrap();
    assert!(card.left() >= panel.right() && card.bottom() <= panel.bottom());
    vcx.simulate_resize(size(gpui::px(640.0), gpui::px(760.0)));
    settle(vcx);
    let card = vcx.debug_bounds("surface-pop-usage-Claude").expect("card");
    assert!(card.right() <= gpui::px(640.0));
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.debug_bounds("surface-pop-usage-Claude").is_none());

    state.update(vcx, |s, _| s.agent_overview_percent = 20.0);
    vcx.simulate_resize(size(gpui::px(1280.0), gpui::px(480.0)));
    settle(vcx);
    let panel = vcx.debug_bounds("overview-panel").unwrap();
    let usage = vcx.debug_bounds("overview-usage").unwrap();
    assert!(usage.bottom() <= panel.bottom());
    assert!(usage.top() - panel.top() >= gpui::px(90.0));
}

#[gpui::test]
fn overview_knows_the_subagents_of_the_threads_other_chats(cx: &mut TestAppContext) {
    let Bench {
        rt,
        state,
        project_id,
        chat,
        vcx,
    } = open_workbench(cx, 1280.0);
    rt.rename_chat(&project_id, &chat, "Exports").unwrap();
    let side = rt.create_side_thread(&project_id, &chat).unwrap();
    let helper = rt.create_chat(&project_id).unwrap();
    rt.database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,
               root_chat_id,depth,lifecycle,created_at,updated_at)
             VALUES(?1,?2,?3,?3,1,'running',1,1)",
            [&helper, &project_id, &side],
        )
        .unwrap();
    state.update(vcx, |s, cx| {
        s.show_overview(cx);
        let event = BackendEvent::ProjectionChanged {
            project_id: project_id.clone(),
            chat_id: chat.clone(),
        };
        s.handle_backend_event(event, cx);
    });
    for _ in 0..3 {
        settle(vcx);
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
    }
    settle(vcx);
    let known = state.read_with(vcx, |s, _| s.delegated_subthreads_for(&side).len());
    assert_eq!(known, 1);
}

fn model(id: &str, default: bool) -> ModelOption {
    ModelOption {
        id: id.to_owned(),
        name: format!("Model {id}"),
        description: None,
        is_default: Some(default),
        context_window: Some(200_000),
        effort_levels: Some(vec!["low".into(), "high".into()]),
    }
}

fn harness(id: &str) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: "Test".into(),
        description: String::new(),
        install_state: "available".into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(format!("{id}-acp")),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.0.0".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: None,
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
fn narrow_model_picker_drills_in_place_in_one_bounded_card(cx: &mut TestAppContext) {
    let Bench { state, vcx, .. } = open_workbench(cx, 640.0);
    state.update(vcx, |s, cx| {
        s.harnesses = vec![harness("h-test")];
        s.selected_harness_id = Some("h-test".into());
        let models = (0..12)
            .map(|i| model(&format!("m{i:02}"), i == 0))
            .collect();
        s.cache_harness_models("h-test".into(), models);
        cx.notify();
    });
    settle(vcx);
    let bounded = |vcx: &mut VisualTestContext| {
        let b = vcx.debug_bounds("m-picker-card-primary").expect("one card");
        assert!(f32::from(b.size.width) <= 320.5 && f32::from(b.size.height) <= 360.5);
    };

    click(vcx, "comp-model-primary");
    bounded(vcx);
    // More -> Older -> Back -> Back -> Effort, all inside the same card.
    click(vcx, "m-more-btn-primary");
    bounded(vcx);
    assert!(vcx.debug_bounds("m-more-primary-0").is_some());
    click(vcx, "m-older-btn-primary");
    bounded(vcx);
    assert!(vcx.debug_bounds("m-older-primary-0").is_some());
    click(vcx, "m-drill-back-primary");
    assert!(
        vcx.debug_bounds("m-more-primary-0").is_some(),
        "Older backs to More"
    );
    click(vcx, "m-drill-back-primary");
    assert!(
        vcx.debug_bounds("m-drill-back-primary").is_none(),
        "More backs to root"
    );
    click(vcx, "m-effort-row-primary");
    bounded(vcx);
    assert!(vcx.debug_bounds("m-eff-def-primary").is_some());
    click(vcx, "m-drill-back-primary");

    // Drilled rows are clickable and select in place.
    click(vcx, "m-more-btn-primary");
    click(vcx, "m-older-btn-primary");
    click(vcx, "m-older-primary-0");
    let picked = state.read_with(vcx, |s, _| s.selected_model_id.clone());
    assert!(
        picked.is_some_and(|m| m.as_str() >= "m07"),
        "older model selected"
    );
    if vcx.debug_bounds("m-picker-card-primary").is_none() {
        click(vcx, "comp-model-primary");
    }
    if vcx.debug_bounds("m-drill-back-primary").is_some() {
        click(vcx, "m-drill-back-primary");
    }
    click(vcx, "m-effort-row-primary");
    click(vcx, "m-eff-primary-high");
    assert_eq!(
        state.read_with(vcx, |s, _| s.selected_effort.clone()),
        Some("high".into())
    );
}

#[gpui::test]
fn choosing_an_effort_under_another_harness_tab_switches_the_chat_to_it(cx: &mut TestAppContext) {
    let Bench { state, vcx, .. } = open_workbench(cx, 640.0);
    state.update(vcx, |s, cx| {
        s.harnesses = vec![harness("h-one"), harness("h-two")];
        s.selected_harness_id = Some("h-one".into());
        s.cache_harness_models("h-one".into(), vec![model("one", true)]);
        let two = ["two", "b", "c", "d"].map(|id| model(id, id == "two"));
        s.cache_harness_models("h-two".into(), two.into());
        cx.notify();
    });
    settle(vcx);

    click(vcx, "comp-model-primary");
    let tabs = vcx.debug_bounds("h-tab-primary-h-one");
    assert!(vcx.debug_bounds("m-most-primary-0-check").is_some());
    click(vcx, "h-tab-primary-h-two");
    assert_eq!(vcx.debug_bounds("h-tab-primary-h-one"), tabs);
    assert!(vcx.debug_bounds("m-most-primary-0-check").is_none());
    click(vcx, "m-effort-row-primary");
    click(vcx, "m-eff-primary-high");

    state.read_with(vcx, |s, _| {
        assert_eq!(s.selected_harness_id.as_deref(), Some("h-two"));
        assert_eq!(s.selected_model_id.as_deref(), Some("two"));
        assert_eq!(s.selected_effort.as_deref(), Some("high"));
    });
}

#[test]
fn overview_git_model_reports_repos_prs_and_gh_honestly() {
    use sage_domain::repository::{ProjectRepositoryStatus, RootRepositoryStatus};
    use sage_gpui::shell::overview_git_model::{
        build_overview_git_model, pr_row_tooltip, pr_state_label,
    };
    use sage_repo_state::ForgeStatus;
    use sage_workbench_store::{PullRequestRecord, PullRequestState};

    let repo = |id: &str, branch: &str, changes: usize, overflowed: bool| RootRepositoryStatus {
        state: "repository".into(),
        branch: Some(branch.into()),
        ahead: 2,
        changes: (0..changes)
            .map(|i| sage_domain::repository::FileChange {
                resource: sage_domain::resource::ResourceRef {
                    root_id: id.into(),
                    relative_path: format!("f{i}"),
                },
                original_resource: None,
                index_status: String::new(),
                worktree_status: "modified".into(),
                additions: None,
                deletions: None,
                blob_hash: None,
                by_command: false,
            })
            .collect(),
        changes_overflowed: overflowed,
        ..RootRepositoryStatus::not_repository(id, 1)
    };
    let status = |roots| ProjectRepositoryStatus {
        roots,
        truncated: false,
        elapsed_ms: 1,
    };
    let pr = |n: u64, state| PullRequestRecord {
        host: "github.com".into(),
        repo: "octo/sage".into(),
        number: n,
        url: format!("https://github.com/octo/sage/pull/{n}"),
        state,
        ..Default::default()
    };

    // Two roots on one branch: one chip; the capped root reads `300+`.
    let two = status(vec![
        repo("a", "main", 300, true),
        repo("b", "main", 3, false),
    ]);
    let model = build_overview_git_model(&two, &[], &[], None, 0, false);
    assert_eq!(model.branches, ["main"]);
    let dirty: Vec<_> = model.repos.iter().map(|r| r.dirty_label.clone()).collect();
    assert_eq!(dirty, [Some("300+".to_owned()), Some("3".to_owned())]);
    assert_eq!(model.scope_message, None);

    // A cold project still loading reads neutral, never "No folder attached".
    for (roots, refreshing, expected) in [
        (vec![], true, "Checking Git status…"),
        (vec![], false, "No folder attached to this chat's project"),
        (
            vec![RootRepositoryStatus::not_repository("a", 1)],
            true,
            "No Git repository in this project",
        ),
        (
            vec![RootRepositoryStatus::unavailable("a", "bad HEAD")],
            false,
            "Git status unavailable: bad HEAD",
        ),
    ] {
        let model = build_overview_git_model(&status(roots), &[], &[], None, 0, refreshing);
        assert_eq!(model.scope_message.as_deref(), Some(expected));
    }

    // Chat PRs first, branch PRs deduped by URL; Unknown never poses as a state.
    let chat = [pr(7, PullRequestState::Unknown)];
    let branch = [pr(7, PullRequestState::Open), pr(9, PullRequestState::Open)];
    let model = build_overview_git_model(&status(vec![]), &chat, &branch, None, 0, false);
    let rows: Vec<_> = model
        .prs
        .iter()
        .map(|p| (p.number, pr_state_label(p.state)))
        .collect();
    assert_eq!(rows, [(7, "Status unavailable"), (9, "Open")]);

    for (forge, hint) in [
        (ForgeStatus::Ready, None),
        (
            ForgeStatus::GhMissing,
            Some("Install GitHub CLI (gh) to see pull request status"),
        ),
        (
            ForgeStatus::NotAuthenticated,
            Some("Run `gh auth login` to see pull request status"),
        ),
        (
            ForgeStatus::RateLimited {
                reset_at_ms: 90_000,
            },
            Some("GitHub rate limit reached · retrying in 2 min"),
        ),
    ] {
        let model = build_overview_git_model(&status(vec![]), &chat, &[], Some(&forge), 0, false);
        assert_eq!(model.forge_hint.as_deref(), hint);
    }

    let mut open_pr = pr(42, PullRequestState::Open);
    open_pr.title = Some("Polish overview".into());
    assert_eq!(
        pr_row_tooltip(&open_pr),
        "PR #42 · Polish overview · Open (octo/sage)"
    );
    assert_eq!(
        pr_row_tooltip(&pr(7, PullRequestState::Merged)),
        "PR #7 · octo/sage · Merged"
    );
}
