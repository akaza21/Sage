//! Black-box GPUI contracts for Overview, Branch switcher, and Appearance polish:
//! 1. `PR05-PRE-1`: Clicking toast cards or their `X` buttons never dismisses open modals.
//! 2. `PR06d-R1-O7` + `O3-7` + Owner directives: Overview `Artifacts` excludes `Changed Files`,
//!    shows the true total count (`7`) past the 5-row cap, keeps a single clean titlebar Overview
//!    icon with zero duplicate chat-header icon, renders Source Control icon + PR rows, omits the
//!    orange `changed` text in the branch switcher, and keeps all 5 theme cards equal width with
//!    a `>= 120 px` floor across Settings modal (`1280`/`946`/`800`/`640 px`) and the Editor
//!    Settings tab beside a wide tool rail and docked review drawer.

use std::path::PathBuf;

use gpui::{
    AppContext as _, Background, Bounds, Context, IntoElement, Modifiers, Pixels, Render,
    TestAppContext, VisualTestContext, Window, px, size,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageRootId,
    SageTurnId,
};
use sage_acp_protocol::intent::{SafeResourceLocation, SafeResourceRef};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, ToolPresentation, TurnProjection};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, ArchivedUndo, LoadedChat, SettingsSection, WorkbenchState};
use sage_ui_model::ChatViewModelCache;
use sage_workbench_store::{PullRequestRecord, PullRequestState, SurfacePreferences, UiTheme};

struct Host(gpui::Entity<WorkbenchView>);

impl Render for Host {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn click_sel(vcx: &mut VisualTestContext, sel: &'static str) {
    let b = vcx.debug_bounds(sel).expect(sel);
    vcx.simulate_click(b.center(), Modifiers::default());
    settle(vcx);
}

fn has_accent_quad_near(
    vcx: &mut VisualTestContext,
    target: Bounds<Pixels>,
    accent: gpui::Hsla,
) -> bool {
    let expected = Background::from(accent);
    vcx.update(|w, _| {
        let scale = w.scale_factor();
        let pad = 4.5 * scale;
        let x0 = f32::from(target.origin.x) * scale - pad;
        let y0 = f32::from(target.origin.y) * scale - pad;
        let x1 = f32::from(target.origin.x + target.size.width) * scale + pad;
        let y1 = f32::from(target.origin.y + target.size.height) * scale + pad;
        w.painted_quads().into_iter().any(|q| {
            if q.background != expected {
                return false;
            }
            let qx0 = q.bounds.origin.x.0;
            let qy0 = q.bounds.origin.y.0;
            let qx1 = qx0 + q.bounds.size.width.0;
            let qy1 = qy0 + q.bounds.size.height.0;
            qx0 < x1 && qx1 > x0 && qy0 < y1 && qy1 > y0
        })
    })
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

#[gpui::test]
fn closing_the_terminal_returns_the_focus_to_the_field_used_before(cx: &mut TestAppContext) {
    let bench = open_bench(cx, 1280.0);
    let in_terminal = |vcx: &mut VisualTestContext| {
        vcx.update(|w, _| {
            w.context_stack()
                .iter()
                .any(|context| context.contains("Terminal"))
        })
    };
    bench.state.update(bench.vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    settle(bench.vcx);
    let open_and_close_terminal = |vcx: &mut VisualTestContext| {
        vcx.simulate_keystrokes("ctrl-j");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !in_terminal(vcx) {
            assert!(std::time::Instant::now() < deadline);
            settle(vcx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        vcx.simulate_keystrokes("ctrl-j");
        settle(vcx);
        assert!(!in_terminal(vcx));
    };
    open_and_close_terminal(bench.vcx);
    bench.vcx.simulate_input("a");
    settle(bench.vcx);
    let draft = bench.state.read_with(bench.vcx, |s, _| {
        s.composer_drafts.get(&bench.chat_a).cloned()
    });
    assert_eq!(draft.as_deref(), Some("a"));
    bench.vcx.simulate_keystrokes("ctrl-f");
    settle(bench.vcx);
    let find_field = bench.vcx.update(|w, cx| w.focused(cx));
    open_and_close_terminal(bench.vcx);
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), find_field);
    bench.rt.terminals().shutdown().unwrap();
}

#[gpui::test]
fn pr05_pre_1_toast_interaction_and_dismiss_never_close_modal_overlay(cx: &mut TestAppContext) {
    let bench = open_bench(cx, 1280.0);
    for overlay in [ActiveOverlay::QuickOpen, ActiveOverlay::CommandPalette] {
        let toast_id = bench.state.update(bench.vcx, |s, cx| {
            s.overlay = Some(overlay);
            s.push_toast("Saved harness settings", false);
            s.undo_archive = Some(ArchivedUndo {
                project_id: bench.project_id.clone(),
                chat_id: bench.chat_b.clone(),
                title: "Archived chat".into(),
            });
            cx.notify();
            s.toasts.last().unwrap().id
        });
        settle(bench.vcx);

        let card_sel: &'static str = Box::leak(format!("toast-card-{toast_id}").into_boxed_str());
        let dismiss_sel: &'static str =
            Box::leak(format!("toast-dismiss-{toast_id}").into_boxed_str());

        click_sel(bench.vcx, card_sel);
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay)
        );

        click_sel(bench.vcx, dismiss_sel);
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay)
        );
        assert!(bench.state.read_with(bench.vcx, |s, _| s.toasts.is_empty()));

        click_sel(bench.vcx, "toast-undo-archive-dismiss");
        assert_eq!(
            bench.state.read_with(bench.vcx, |s, _| s.overlay),
            Some(overlay)
        );
        assert!(
            bench
                .state
                .read_with(bench.vcx, |s, _| s.undo_archive.is_none())
        );
    }
}

#[gpui::test]
fn pr06d_r1_o7_artifacts_purity_and_clean_overview_toggles(cx: &mut TestAppContext) {
    let bench = open_bench(cx, 1280.0);
    let chat_a = bench.chat_a.clone();
    let mut page = bench.rt.load_chat_page(&bench.project_id, &chat_a).unwrap();
    let sid = SageAgentSessionId::parse("sess-o7").unwrap();
    let tid = SageTurnId::parse("t-o7-edit").unwrap();
    let edited = |id: &str, ordinal: u64, rel: &str| ItemProjection {
        id: SageItemId::parse(id).unwrap(),
        project_id: page.project_id.clone(),
        chat_id: page.chat_id.clone(),
        session_id: sid.clone(),
        turn_id: tid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        tool_state: Some(ToolState::Completed),
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1_000,
        updated_at: 4_000,
        terminal_at: Some(4_000),
        content: ItemContent::ToolCall {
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
        },
    };
    let items = vec![
        edited("i-o7-a", 1, "src/a.rs"),
        edited("i-o7-b", 2, "src/b.rs"),
    ];
    page.turns = BoundedVec::new(
        "turns",
        vec![TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: tid,
            session_id: sid,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1_000,
            updated_at: 4_000,
            terminal_at: Some(4_000),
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
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.chat_pages
            .insert(chat_a.clone(), LoadedChat { page, cache, view });
        s.right_pane_open = false;
        cx.notify();
    });
    settle(bench.vcx);

    // 1. PR06d-R1-O7 + O3-9: Overview is mounted, Changed Files stays visible in Changes,
    //    and changed files alone never fabricate an Artifacts row (`ov-art-0`).
    assert!(
        bench.vcx.debug_bounds("overview-panel").is_some(),
        "overview panel must be mounted before asserting Artifacts absence"
    );
    assert!(
        bench.vcx.debug_bounds("ov-surf-changes-diff").is_some(),
        "Overview Changes row must render +/- totals for the 2 edited files"
    );
    assert!(bench.vcx.debug_bounds("ov-art-0").is_none());

    let add_art = |id: &str, kind, content: &str, now_ms| {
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
    };
    add_art("art-1", ArtifactKind::Markdown, "# One", 1_000);
    add_art("art-2", ArtifactKind::Html, "<html>Two</html>", 2_000);
    let sync_arts = |vcx: &mut VisualTestContext| {
        let ev = BackendEvent::ArtifactsChanged {
            project_id: bench.project_id.clone(),
            chat_id: chat_a.clone(),
        };
        bench.state.update(vcx, |s, cx| {
            s.handle_backend_event(ev, cx);
            s.right_pane_open = false;
            cx.notify();
        });
        settle(vcx);
    };
    sync_arts(bench.vcx);
    for sel in [
        "overview-panel",
        "ov-surf-changes-diff",
        "ov-art-0",
        "ov-art-1",
    ] {
        assert!(bench.vcx.debug_bounds(sel).is_some(), "{sel}");
    }
    assert!(bench.vcx.debug_bounds("ov-art-2").is_none());

    // O3-7: 7 total artifacts cap rows at 5 while the header pill reports `"7"`.
    for i in 3..=7 {
        add_art(
            &format!("art-{i}"),
            ArtifactKind::Markdown,
            "# A",
            i * 1_000,
        );
    }
    sync_arts(bench.vcx);
    assert!(bench.vcx.debug_bounds("ov-art-4").is_some());
    assert!(bench.vcx.debug_bounds("ov-art-5").is_none());
    assert!(bench.vcx.debug_bounds("ov-artifacts-count-7").is_some());
    assert!(bench.vcx.debug_bounds("ov-artifacts-count-5").is_none());

    // Directives 2, 3, 4: Source Control header icon, PR icon rows without right-hand text pills,
    // and branch switcher popover omitting the dirty-count banner (repo label keeps full width).
    let pr = |number, title: &str, state| PullRequestRecord {
        host: "github.com".into(),
        repo: "octo/sage".into(),
        number,
        title: Some(title.into()),
        url: format!("https://github.com/octo/sage/pull/{number}"),
        state,
        ..Default::default()
    };
    let mut clean_root = sage_domain::repository::RootRepositoryStatus::not_repository("root-a", 1);
    clean_root.state = "repository".into();
    clean_root.branch = Some("main".into());
    bench.state.update(bench.vcx, |s, cx| {
        s.repositories.roots = vec![clean_root.clone()];
        s.repositories.truncated = false;
        s.chat_pull_requests.insert(
            chat_a.clone(),
            vec![
                pr(101, "Open fix", PullRequestState::Open),
                pr(102, "Merged fix", PullRequestState::Merged),
            ],
        );
        cx.notify();
    });
    settle(bench.vcx);
    assert!(bench.vcx.debug_bounds("ov-git-header-icon").is_some());
    for (row_s, icon_s, title_s) in [
        ("ov-pr-0", "ov-pr-icon-0", "ov-pr-title-0"),
        ("ov-pr-1", "ov-pr-icon-1", "ov-pr-title-1"),
    ] {
        let row_b = bench.vcx.debug_bounds(row_s).expect(row_s);
        let icon_b = bench.vcx.debug_bounds(icon_s).expect(icon_s);
        let title_b = bench.vcx.debug_bounds(title_s).expect(title_s);
        assert!(f32::from(icon_b.size.width) >= 12.0 && row_b.contains(&icon_b.center()));
        assert!(
            f32::from(row_b.right() - title_b.right()) <= 6.0,
            "{row_s}: title must reach right padding with no trailing Open/Merged text pill"
        );
    }

    // Measure clean vs 300+-dirty branch popover repo header: with no dirty banner, the repo label
    // keeps identical width and fills to the 8 px right padding (fails on base where "300+ changed"
    // reserves ~80 px to the right of the repo label).
    click_sel(bench.vcx, "comp-foot-branch-primary");
    let clean_label_w = f32::from(
        bench
            .vcx
            .debug_bounds("br-repo-label-primary")
            .expect("br-repo-label-primary")
            .size
            .width,
    );
    bench.vcx.simulate_keystrokes("escape");
    settle(bench.vcx);

    let mut dirty = clean_root;
    dirty.changes_overflowed = true;
    bench.state.update(bench.vcx, |s, cx| {
        s.repositories.roots = vec![dirty];
        s.repositories.truncated = true;
        cx.notify();
    });
    settle(bench.vcx);
    click_sel(bench.vcx, "comp-foot-branch-primary");
    let row_b = bench
        .vcx
        .debug_bounds("br-repo-row-primary")
        .expect("br-repo-row-primary");
    let label_b = bench
        .vcx
        .debug_bounds("br-repo-label-primary")
        .expect("br-repo-label-primary");
    assert!(
        (f32::from(label_b.size.width) - clean_label_w).abs() <= 0.5
            && f32::from(row_b.right() - label_b.right()) <= 10.0,
        "branch popover repo header must not reserve space for a dirty-count banner"
    );
    bench.vcx.simulate_keystrokes("escape");
    settle(bench.vcx);

    // Directive 1: Single clean titlebar Overview icon (no chat-header duplicate) in Dark & Light.
    for theme in [UiTheme::Dark, UiTheme::Light] {
        bench.vcx.simulate_resize(size(px(1280.0), px(760.0)));
        bench.state.update(bench.vcx, |s, cx| {
            s.theme = theme;
            s.sidebar_collapsed = true;
            s.right_pane_open = false;
            cx.notify();
        });
        settle(bench.vcx);
        let accent = bench.state.read_with(bench.vcx, |s, _| s.palette().accent);
        assert!(bench.vcx.update(|w, _| {
            w.painted_quads()
                .into_iter()
                .any(|q| q.background == Background::from(accent))
        }));
        let tb_ov = bench
            .vcx
            .debug_bounds("titlebar-overview")
            .expect("titlebar-overview");
        assert!(!has_accent_quad_near(bench.vcx, tb_ov, accent));
        assert!(bench.vcx.debug_bounds("hdr-overview-primary").is_none());
        click_sel(bench.vcx, "titlebar-overview");
        assert!(!bench.state.read_with(bench.vcx, |s, _| s.overview_open));
        click_sel(bench.vcx, "titlebar-overview");
        assert!(bench.state.read_with(bench.vcx, |s, _| s.overview_open));

        bench.vcx.simulate_resize(size(px(946.0), px(760.0)));
        bench.state.update(bench.vcx, |s, cx| {
            s.sidebar_collapsed = false;
            cx.notify();
        });
        settle(bench.vcx);
        assert!(bench.vcx.debug_bounds("hdr-overview-primary").is_none());
        assert!(bench.vcx.debug_bounds("overview-panel").is_none());
        click_sel(bench.vcx, "titlebar-overview");
        assert!(bench.vcx.debug_bounds("overview-panel").is_some());
        click_sel(bench.vcx, "titlebar-overview");
        assert!(bench.vcx.debug_bounds("overview-panel").is_none());
    }

    // Directive 6 (`R10` + `R11`): Theme grid measures its actual laid-out width across both
    // the closed Surface sidebar (`1280`/`946`/`800` keep 3 + 2 equal cards >= 120 px; `640` wraps
    // cleanly) and the open one.
    let theme_card_bounds = |vcx: &mut VisualTestContext| -> Vec<(f32, f32)> {
        [
            "appearance-theme-linear-charcoal",
            "appearance-theme-obsidian",
            "appearance-theme-warm-slate",
            "appearance-theme-light",
            "appearance-theme-system",
        ]
        .into_iter()
        .map(|sel| {
            let b = vcx.debug_bounds(sel).expect(sel);
            (f32::from(b.size.width), f32::from(b.origin.y))
        })
        .collect()
    };

    bench.state.update(bench.vcx, |s, cx| {
        s.open_settings_section(SettingsSection::Appearance, cx)
    });
    for w in [1280.0_f32, 946.0_f32, 800.0_f32, 640.0_f32] {
        bench.vcx.simulate_resize(size(px(w), px(760.0)));
        settle(bench.vcx);
        let cards = theme_card_bounds(bench.vcx);
        let w0 = cards[0].0;
        assert!(
            w0 >= 120.0 && cards.iter().all(|&(cw, _)| (cw - w0).abs() <= 1.0),
            "Settings {w}px: {cards:?}"
        );
        if w >= 800.0 {
            assert!(
                (cards[1].1 - cards[0].1).abs() <= 1.0
                    && (cards[2].1 - cards[0].1).abs() <= 1.0
                    && cards[3].1 > cards[0].1 + 10.0
                    && (cards[4].1 - cards[3].1).abs() <= 1.0,
                "Settings {w}px must render 3 + 2 equal cards: {cards:?}"
            );
        }
    }

    bench.state.update(bench.vcx, |s, cx| {
        let prefs = SurfacePreferences {
            show_labels: true,
            ..s.surface_prefs
        };
        s.set_surface_prefs(prefs, cx);
    });
    for (w, columns) in [(900.0_f32, 2), (700.0_f32, 1)] {
        bench.vcx.simulate_resize(size(px(w), px(760.0)));
        settle(bench.vcx);
        let cards = theme_card_bounds(bench.vcx);
        let first_row = cards
            .iter()
            .filter(|card| (card.1 - cards[0].1).abs() <= 1.0)
            .count();
        assert!(
            cards[0].0 >= 120.0 && first_row == columns,
            "Settings beside the open sidebar at {w}px: {cards:?}"
        );
    }
}

#[gpui::test]
fn a_terminal_opened_from_the_command_palette_takes_the_focus(cx: &mut TestAppContext) {
    let bench = open_bench(cx, 1280.0);
    for mode in [WorkbenchWindowMode::Agent, WorkbenchWindowMode::Editor] {
        bench.state.update(bench.vcx, |s, cx| {
            s.set_window_mode(mode, cx);
            s.overlay = Some(ActiveOverlay::CommandPalette);
            cx.notify();
        });
        settle(bench.vcx);
        bench.vcx.simulate_input("Toggle Terminal");
        settle(bench.vcx);
        bench.vcx.simulate_keystrokes("enter");
        settle(bench.vcx);
        assert_eq!(bench.state.read_with(bench.vcx, |s, _| s.overlay), None);
        assert!(
            bench.vcx.update(|w, _| w
                .context_stack()
                .iter()
                .any(|context| context.contains("Terminal"))),
            "{mode:?}"
        );
    }
    bench.rt.terminals().shutdown().unwrap();
}

fn run_sql(bench: &Bench<'_>, sql: &str) {
    let connection = bench.rt.database().write_connection().unwrap();
    connection.execute_batch(sql).unwrap();
}

fn add_turn(bench: &Bench<'_>, turn: usize, file: &str, edits: usize) {
    let (project, chat) = (&bench.project_id, &bench.chat_a);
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
    let mut bench = open_bench(cx, 1280.0);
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
            bench.project_id, bench.chat_a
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
    let (chat, fork) = (bench.chat_a.clone(), bench.chat_b.clone());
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
