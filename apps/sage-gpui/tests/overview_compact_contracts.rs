//! PR-06d compact Overview + narrow model picker contracts:
//! 1. A wide chat docks a <= 270 px Overview; when the right pane or a narrow window leaves the
//!    chat too thin it auto-hides the docked card without adding a duplicate chat-header icon,
//!    and the single titlebar Overview toggle opens/closes the <= 270 px floating popover.
//!    Artifact rows focus that artifact in the right pane (B3); hysteresis re-docks at >= 732 px.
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

fn width(vcx: &mut VisualTestContext, selector: &'static str) -> f32 {
    f32::from(vcx.debug_bounds(selector).expect(selector).size.width)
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
fn overview_docks_wide_collapses_narrow_and_artifact_rows_focus(cx: &mut TestAppContext) {
    let Bench {
        rt,
        state,
        project_id,
        chat,
        vcx,
    } = open_workbench(cx, 1280.0);
    // Wide: docked inline, compact, single titlebar Overview icon (no duplicate chat-header icon).
    assert!(width(vcx, "overview-panel") <= 270.0);
    assert!(vcx.debug_bounds("titlebar-overview").is_some());
    assert!(vcx.debug_bounds("hdr-overview-primary").is_none());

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

    // The artifact auto-opens the right pane, leaving the chat too thin: docked Overview
    // auto-hides without rendering a duplicate chat-header Overview icon, and overview_visible()
    // flips cleanly across docked -> collapsed -> docked transitions (R9).
    assert!(state.read_with(vcx, |s, _| s.right_pane_open));
    assert!(
        vcx.debug_bounds("overview-panel").is_none(),
        "no inline Overview"
    );
    assert!(!state.read_with(vcx, |s, _| s.overview_visible()));
    assert!(vcx.debug_bounds("titlebar-overview").is_some());
    assert!(vcx.debug_bounds("hdr-overview-primary").is_none());
    state.update(vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.overview_visible()));
    assert!(
        width(vcx, "overview-panel") <= 270.0,
        "re-docks when room returns"
    );

    // Narrow windows auto-hide docked Overview too; the single titlebar Overview button opens
    // the compact popover and closes it cleanly via titlebar toggle, Escape, or X without
    // changing the persisted docked preference.
    vcx.simulate_resize(size(gpui::px(640.0), gpui::px(760.0)));
    settle(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_none());
    assert!(vcx.debug_bounds("hdr-overview-primary").is_none());
    for close in ["titlebar", "escape", "x"] {
        click(vcx, "titlebar-overview");
        assert!(width(vcx, "overview-panel") <= 270.0, "popover is compact");
        if close == "titlebar" {
            click(vcx, "titlebar-overview");
        } else if close == "escape" {
            vcx.simulate_keystrokes("escape");
            settle(vcx);
        } else {
            click(vcx, "overview-close-btn");
        }
        assert!(
            vcx.debug_bounds("overview-panel").is_none(),
            "{close} closes"
        );
        assert!(
            state.read_with(vcx, |s, _| s.overview_open),
            "dock pref kept"
        );
    }

    // B3: an Artifact row switches the right pane to that artifact, not just the lens.
    click(vcx, "titlebar-overview");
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
fn plan_proceed_lives_in_overview_and_hysteresis_keeps_single_toggle(cx: &mut TestAppContext) {
    use sage_acp_protocol::contract::{BoundedVec, SafeText};
    use sage_acp_protocol::lifecycle::TurnState;
    use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState};

    let mut bench = open_workbench(cx, 1280.0);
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
    let panel = vcx.debug_bounds("overview-panel").expect("docked Overview");
    let proceed = vcx
        .debug_bounds("ov-plan-proceed")
        .expect("Proceed in Overview");
    assert!(
        panel.contains(&proceed.center()),
        "Proceed sits inside Overview Tasks"
    );

    // Hysteresis sits on the re-dock side: docked Overview auto-hides under 708 px and re-docks
    // only at >= 732 px, with zero duplicate chat-header icon and synced overview_visible() (R9).
    let chrome = 1280.0 - width(vcx, "chat-pane-primary");
    for (pane_w, docked) in [(700.0, false), (720.0, false), (740.0, true)] {
        vcx.simulate_resize(size(gpui::px(chrome + pane_w), gpui::px(760.0)));
        settle(vcx);
        assert_eq!(
            vcx.debug_bounds("overview-panel").is_some(),
            docked,
            "{pane_w} px pane"
        );
        assert_eq!(
            bench.state.read_with(vcx, |s, _| s.overview_visible()),
            docked,
            "overview_visible() synced at {pane_w} px"
        );
        assert!(vcx.debug_bounds("titlebar-overview").is_some());
        assert!(vcx.debug_bounds("hdr-overview-primary").is_none());
    }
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

fn run_sql(bench: &Bench<'_>, sql: &str) {
    let connection = bench.rt.database().write_connection().unwrap();
    connection.execute_batch(sql).unwrap();
}

fn add_turn(bench: &Bench<'_>, turn: usize, file: &str, edits: usize) {
    let (project, chat) = (&bench.project_id, &bench.chat);
    let layout = bench.rt.bootstrap().unwrap().project.unwrap();
    let root = &layout.roots[0].id;
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{root}","relativePath":"{file}"}}}},"summary":"Updated","additions":1,"deletions":0,"operation":"updated","truncated":false}}}}"#
    );
    let digest = sage_acp_store::hex_digest(edit.as_bytes());
    run_sql(
        bench,
        &format!(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('t-{turn}','{project}','{chat}','s',1,{turn},'t-{turn}','completed',
               'correlated',1,1,1);
             WITH RECURSIVE edits(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM edits WHERE n<{edits})
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             SELECT 'i-{turn}-'||n,'{project}','{chat}','s','t-{turn}',1,{turn}*1000+n,'primary',
               'fileChangeDiff','completed','{edit}',{},'{digest}',1,1,1 FROM edits;",
            edit.len()
        ),
    );
}

#[gpui::test]
fn this_chat_counts_the_edits_of_turns_that_are_not_loaded(cx: &mut TestAppContext) {
    let mut bench = open_workbench(cx, 1280.0);
    let capabilities = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
    run_sql(
        &bench,
        &format!(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             VALUES('s','{0}','{1}',0,'sage-simulator',printf('%064d',0),'{capabilities}','ready','cold',1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at)
             VALUES('{0}','{1}','s',1,'running',printf('%064d',0),1);",
            bench.project_id, bench.chat
        ),
    );
    let long_turn = 10;
    for turn in 1..=25 {
        let edits = if turn == long_turn { 300 } else { 1 };
        add_turn(&bench, turn, &format!("{turn}.rs"), edits);
    }
    let counted = |bench: &mut Bench<'_>, chat: &str| {
        bench.state.update(bench.vcx, |s, cx| {
            s.select_chat(chat.to_owned(), cx);
            s.reload_chat_page(&bench.project_id, chat, cx);
        });
        settle(bench.vcx);
        bench.state.read_with(bench.vcx, |s, _| {
            let files = s.active_chat_edited_files(false);
            let lines: u64 = files.iter().filter_map(|file| file.additions).sum();
            (files.len(), lines)
        })
    };
    let chat = bench.chat.clone();
    let fork = bench.rt.create_chat(&bench.project_id).unwrap();
    assert_eq!(counted(&mut bench, &chat), (25, 324));

    add_turn(&bench, 26, "1.rs", 1);
    assert_eq!(counted(&mut bench, &chat), (25, 325));

    run_sql(
        &bench,
        &format!(
            "INSERT INTO chat_lineage VALUES('{0}','{fork}','{0}','{chat}','s','t-25',
               'nativeFork',NULL,1);",
            bench.project_id
        ),
    );
    assert_eq!(counted(&mut bench, &fork), (25, 324), "a fork of turn 25");
}
