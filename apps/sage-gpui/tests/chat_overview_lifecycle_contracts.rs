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
use sage_domain::resource::ResourceRef;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, ArchivedUndo, LoadedChat, SettingsSection, WorkbenchState};
use sage_ui_model::{ChatViewModelCache, EditorChatPopoverMode, EditorReviewIntent};
use sage_workbench_store::{PullRequestRecord, PullRequestState, UiTheme};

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
    let draft = |vcx: &mut VisualTestContext| {
        bench
            .state
            .read_with(vcx, |s, _| s.composer_drafts.get(&bench.chat_a).cloned())
    };
    for (typed, message) in [("a", "a"), ("b", "ab")] {
        open_and_close_terminal(bench.vcx);
        bench.vcx.simulate_input(typed);
        settle(bench.vcx);
        assert_eq!(draft(bench.vcx).as_deref(), Some(message));
    }
    bench.vcx.simulate_keystrokes("ctrl-f");
    settle(bench.vcx);
    let find_field = bench.vcx.update(|w, cx| w.focused(cx));
    open_and_close_terminal(bench.vcx);
    assert_eq!(bench.vcx.update(|w, cx| w.focused(cx)), find_field);
    bench.vcx.simulate_input("c");
    settle(bench.vcx);
    assert_eq!(draft(bench.vcx).as_deref(), Some("ab"));
    bench.rt.terminals().shutdown().unwrap();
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
    // Settings modal (`1280`/`946`/`800` keep 3 + 2 equal cards >= 120 px; `640` wraps cleanly)
    // and the Editor-mode Settings tab beside a wide tool rail and docked 340 px review drawer.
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
            "modal {w}px: {cards:?}"
        );
        if w >= 800.0 {
            assert!(
                (cards[1].1 - cards[0].1).abs() <= 1.0
                    && (cards[2].1 - cards[0].1).abs() <= 1.0
                    && cards[3].1 > cards[0].1 + 10.0
                    && (cards[4].1 - cards[3].1).abs() <= 1.0,
                "modal {w}px must render 3 + 2 equal cards: {cards:?}"
            );
        }
    }

    // Editor-mode Settings tab host (`R10`): real width beside tool rail + docked review drawer.
    let editor_root_id = bench.state.read_with(bench.vcx, |s, _| {
        s.active_project.as_ref().unwrap().roots[0].id.clone()
    });
    bench.vcx.simulate_resize(size(px(1280.0), px(760.0)));
    bench.state.update(bench.vcx, |s, cx| {
        s.overlay = None;
        s.sidebar_collapsed = false;
        s.enter_editor_review_for_file(
            ResourceRef {
                root_id: editor_root_id.clone(),
                relative_path: "src/lib.rs".into(),
            },
            cx,
        );
        s.dispatch_review_intent(
            EditorReviewIntent::SetPopoverMode {
                popover_mode: EditorChatPopoverMode::Docked,
            },
            cx,
        );
        s.open_settings_section(SettingsSection::Appearance, cx);
    });
    settle(bench.vcx);
    let docked_cards = theme_card_bounds(bench.vcx);
    let dw0 = docked_cards[0].0;
    assert!(
        dw0 >= 120.0
            && docked_cards.iter().all(|&(cw, _)| (cw - dw0).abs() <= 1.0)
            && (docked_cards[1].1 - docked_cards[0].1).abs() <= 1.0
            && docked_cards[2].1 > docked_cards[0].1 + 10.0,
        "editor Settings tab beside 272px rail + 340px review drawer must wrap to 2 equal cols >= 120px: {docked_cards:?}"
    );

    bench.state.update(bench.vcx, |s, cx| {
        s.set_editor_tool_rail_width(420.0, cx);
    });
    settle(bench.vcx);
    let wide_rail_cards = theme_card_bounds(bench.vcx);
    let ww0 = wide_rail_cards[0].0;
    assert!(
        ww0 >= 120.0
            && wide_rail_cards
                .iter()
                .all(|&(cw, _)| (cw - ww0).abs() <= 1.0)
            && wide_rail_cards[1].1 > wide_rail_cards[0].1 + 10.0,
        "editor Settings tab beside 420px rail + 340px review drawer must wrap to 1 col >= 120px: {wide_rail_cards:?}"
    );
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
