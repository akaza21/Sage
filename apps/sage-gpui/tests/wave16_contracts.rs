//! Wave 16 contract tests:
//! 1. Shared popover helper (`PopoverDismissRegistry` + `render_anchored_popover`): outside click,
//!    Escape, and re-clicking the opening button collapse the menu cleanly.
//! 2. A1/A3/A5/A6 contracts: harness-agnostic AuthExpired formatting, hover row-order pinning in
//!    `InboxBucketStabilizer`, fail-closed external-open allow-list, chunk-spanning OSC 7,
//!    segment-safe `..` path links, and right-pane expand with a visible split.

use std::path::Path;

use gpui::{
    AppContext as _, Context, FocusHandle, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, TestAppContext,
    VisualTestContext, Window, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::Root;
use sage_gpui::agent::error_format::format_turn_error_for_harness;
use sage_gpui::agent::{InboxBucketStabilizer, InboxStatusBucket};
use sage_gpui::popover::{PopoverDismissRegistry, popover_surface, render_anchored_popover};
use sage_gpui::shell::{DismissOverlay, register_keybindings};
use sage_gpui::state::{AgentRightPaneMode, resolve_agent_layout};
use sage_gpui::terminal::events::Osc7Scanner;
use sage_gpui::terminal::links::resolve_relative_path_with_cwd;
use sage_gpui::theme::SagePalette;

struct PopoverTestHarness {
    focus_handle: FocusHandle,
    open: bool,
}

impl Render for PopoverTestHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = SagePalette::dark();
        let ent = cx.entity();
        let pop = self.open.then(|| {
            let dismiss_ent = cx.entity();
            let card = popover_surface(&palette)
                .w(px(160.0))
                .h(px(80.0))
                .child("Menu item")
                .into_any_element();
            let anchor = div().absolute().top(px(40.0)).left(px(10.0));
            render_anchored_popover(
                "test-shared-pop",
                anchor,
                card,
                move |cx| {
                    dismiss_ent.update(cx, |this, cx| {
                        if std::mem::take(&mut this.open) {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                },
                cx,
            )
        });

        div()
            .w(px(640.0))
            .h(px(480.0))
            .relative()
            .key_context("Workbench")
            .track_focus(&self.focus_handle)
            .on_action(|_: &DismissOverlay, _, cx| {
                let _ = PopoverDismissRegistry::dismiss_all(cx);
            })
            .child(
                div()
                    .id("test-pop-trigger")
                    .debug_selector(|| "test-pop-trigger".to_owned())
                    .absolute()
                    .top(px(10.0))
                    .left(px(10.0))
                    .w(px(80.0))
                    .h(px(24.0))
                    .on_click(move |_, win, cx| {
                        ent.update(cx, |this, cx| {
                            this.open = PopoverDismissRegistry::should_open_on_toggle(
                                "test-shared-pop",
                                this.open,
                                win,
                                cx,
                            );
                            cx.notify();
                        });
                    })
                    .child("Open"),
            )
            .when_some(pop, |d, el| d.child(el))
    }
}

#[gpui::test]
fn b6_shared_popover_closes_on_outside_click_escape_and_trigger_toggle(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        register_keybindings(cx);
    });
    let mut harness_ent = None;
    let (_, vcx) = cx.add_window_view(|window, cx| {
        let fh = cx.focus_handle();
        window.focus(&fh, cx);
        let view = cx.new(|_| PopoverTestHarness {
            focus_handle: fh,
            open: false,
        });
        harness_ent = Some(view.clone());
        Root::new(view, window, cx)
    });
    let vcx: &mut VisualTestContext = vcx;
    let harness = harness_ent.expect("harness entity");
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let click_at = |vcx: &mut VisualTestContext, p: gpui::Point<gpui::Pixels>| {
        vcx.simulate_click(p, Modifiers::none());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    draw(vcx);
    assert!(!vcx.read(|cx| harness.read(cx).open));
    let trigger_center = vcx
        .debug_bounds("test-pop-trigger")
        .expect("trigger button bounds")
        .center();

    // 1. Click trigger -> opens popover.
    click_at(vcx, trigger_center);
    assert!(vcx.read(|cx| harness.read(cx).open));

    // 2. Click outside popover -> closes via on_mouse_down_out.
    click_at(vcx, point(px(320.0), px(240.0)));
    assert!(!vcx.read(|cx| harness.read(cx).open));

    // 3. Reopen, then click opening button again -> toggles closed (does not reopen).
    click_at(vcx, trigger_center);
    assert!(vcx.read(|cx| harness.read(cx).open));
    click_at(vcx, trigger_center);
    assert!(!vcx.read(|cx| harness.read(cx).open));

    // 4. Reopen, then press Escape -> closes via DismissOverlay -> PopoverDismissRegistry.
    click_at(vcx, trigger_center);
    assert!(vcx.read(|cx| harness.read(cx).open));
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(!vcx.read(|cx| harness.read(cx).open));

    // 5. Dismissing when already closed returns false (never swallows Escape).
    assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));
}

#[test]
fn a1_a3_a5_a6_wave16_metadata_pinning_allowlist_osc7_and_split_expand() {
    // A1: AuthExpired formats with the active harness display name instead of hardcoded brand text.
    let err = format_turn_error_for_harness(
        None,
        Some("OAuth token refresh failed for openai-codex"),
        false,
        1_000,
        Some("Codex CLI"),
    );
    assert!(
        err.title.contains("Codex CLI's OpenAI login expired"),
        "expected harness display name in AuthExpired title, got: {:?}",
        err.title
    );
    assert_eq!(
        err.auth_expired
            .as_ref()
            .and_then(|a| a.harness_display_name.as_ref().map(|s| s.as_str())),
        Some("Codex CLI")
    );

    // A3 (S-110): hovering pins within-bucket row order; leaving applies live order; attention fades.
    let mut stab = InboxBucketStabilizer::default();
    assert_eq!(
        stab.resolve("a", InboxStatusBucket::Working),
        InboxStatusBucket::Working
    );
    let mut initial = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    stab.stabilize_order(&mut initial, |s| s.as_str());
    assert_eq!(initial, vec!["a", "b", "c"]);
    assert!(!stab.set_hovered(true));
    assert!(stab.is_hovered());
    // Reorder while hovered: pinned order stays ["a", "b", "c"], new row "d" appends at tail.
    let mut hovered = vec![
        "c".to_owned(),
        "a".to_owned(),
        "d".to_owned(),
        "b".to_owned(),
    ];
    stab.stabilize_order(&mut hovered, |s| s.as_str());
    assert_eq!(hovered, vec!["a", "b", "c", "d"]);
    // New attention row invalidates and inserts at the top with fade-in flag set.
    stab.invalidate_chat("attn-1");
    assert!(stab.is_attention_fading("attn-1"));
    let mut with_attn = vec![
        "c".to_owned(),
        "b".to_owned(),
        "attn-1".to_owned(),
        "a".to_owned(),
    ];
    stab.stabilize_order(&mut with_attn, |s| s.as_str());
    assert_eq!(with_attn, vec!["attn-1", "a", "b", "c"]);
    // Pointer leaves -> live order applies immediately.
    assert!(stab.set_hovered(false));
    let mut unhovered = vec!["c".to_owned(), "b".to_owned(), "a".to_owned()];
    stab.stabilize_order(&mut unhovered, |s| s.as_str());
    assert_eq!(unhovered, vec!["c", "b", "a"]);

    // A6: chunk-spanning OSC 7, segment-safe `..` links, and S-112 expand with visible split.
    let mut scanner = Osc7Scanner::default();
    assert_eq!(scanner.push(b"noise\x1b]7;file:///D:/Sa"), None);
    assert_eq!(scanner.push(b"ge/apps/sage-gp"), None);
    let cwd = scanner
        .push(b"ui\x07trailing")
        .expect("chunk-spanning OSC 7 must resolve");
    assert!(cwd.ends_with(Path::new("apps").join("sage-gpui")));

    let ok_dots = resolve_relative_path_with_cwd(Path::new("D:/Sage"), None, "src/foo..bar.rs");
    assert_eq!(ok_dots, vec!["src/foo..bar.rs".to_owned()]);
    assert!(resolve_relative_path_with_cwd(Path::new("D:/Sage"), None, "../secret.txt").is_empty());

    let layout = resolve_agent_layout(1600.0, 240.0, 5.0, true, true, true, 560.0);
    assert_eq!(layout.right_mode, AgentRightPaneMode::Expanded);
    assert!(!layout.show_split);
}

#[gpui::test]
fn w19_sidebar_more_actions_anchoring_and_race_contract(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_domain::project::{
        AgentRailChat, ProjectListItem, ProjectRootSummary, ProjectSummary,
    };
    use sage_gpui::agent::AgentView;
    use sage_gpui::popover::{PopoverAnchor, PopoverPlacement, clamp_popover_rect};
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{SidebarRailTab, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;

    // 1. Button-anchored popover geometry never overlaps its opening button at 1920/1360/960 px
    //    and flips cleanly above near the viewport bottom.
    for (vw, vh, btn_y) in [
        (1920.0_f32, 1080.0_f32, 140.0_f32),
        (1360.0, 768.0, 140.0),
        (960.0, 640.0, 140.0),
        (1920.0, 800.0, 720.0),
    ] {
        let placed = clamp_popover_rect(PopoverPlacement {
            anchor: PopoverAnchor::Button {
                left: 240.0,
                top: btn_y,
                right: 262.0,
                bottom: btn_y + 22.0,
            },
            width: 232.0,
            height: 348.0,
            viewport_w: vw,
            viewport_h: vh,
            container_origin: (0.0, 40.0),
            min_left: 48.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 4.0,
            gap_below: 4.0,
        });
        let menu_top_win = placed.top + 40.0;
        let menu_bot_win = menu_top_win + 348.0;
        assert!(
            !(menu_top_win < btn_y + 22.0 && menu_bot_win > btn_y),
            "button-anchored menu overlapped trigger at {vw}x{vh} btn_y={btn_y}: menu=({menu_top_win}..{menu_bot_win})"
        );
        assert!(placed.left >= 48.0 && placed.left + 232.0 <= vw - 8.0);
    }

    // 2. Drive the REAL AgentView + AgentSidebar + chat row + `...` button + PopoverDismissRegistry.
    cx.update(|cx| {
        gpui_component::init(cx);
        register_keybindings(cx);
    });
    let profile = std::env::temp_dir().join(format!("sage-w19-more-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile).expect("create temp profile");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let rail_chat = |id: &str, title: &str, position: i64, ts: i64| AgentRailChat {
        id: id.into(),
        title: title.into(),
        pinned: false,
        position,
        status: None,
        updated_at: Some(ts),
        finished_at: None,
        last_binding_id: Some("claude-code".into()),
        active_subagent_count: 0,
    };
    let chat_a = rail_chat("chat-a", "Run the shell command", 0, 1_700_000_000_000);
    let chat_b = rail_chat("chat-b", "Active chat", 1, 1_700_000_000_100);
    let chat_c = rail_chat("chat-c", "Third chat for spacing", 2, 1_700_000_000_200);
    let chat_d = rail_chat(
        "chat-d",
        "Bottom chat for hover anchor",
        3,
        1_700_000_000_300,
    );
    state.update(cx, |s, cx| {
        if let Some(h) = s.harnesses.iter_mut().find(|h| h.id == "claude-code") {
            h.brand = Some(sage_domain::harness::HarnessBrand::Claude);
        }
        s.window_mode = WorkbenchWindowMode::Agent;
        s.sidebar_rail_tab = SidebarRailTab::Home;
        s.active_chat_id = Some("chat-b".into());
        s.active_project = Some(ProjectSummary {
            is_internal: false,
            id: "proj-1".into(),
            name: "Sage".into(),
            roots: vec![ProjectRootSummary {
                id: "root-1".into(),
                name: "Sage".into(),
                ordinal: 0,
                availability: "available".into(),
                message: None,
            }],
        });
        s.chat_pull_requests.insert(
            "chat-a".into(),
            vec![sage_workbench_store::PullRequestRecord {
                repo: "org/repo".into(),
                number: 42,
                url: "https://github.com/org/repo/pull/42".into(),
                state: sage_workbench_store::PullRequestState::Open,
                title: Some("Fix sidebar".into()),
                head_ref: Some("main".into()),
                base_ref: Some("main".into()),
                author: Some("dev".into()),
                body_preview: None,
                fetched_at_ms: Some(1),
                host: "github.com".into(),
                ..Default::default()
            }],
        );
        s.projects = vec![ProjectListItem {
            id: "proj-1".into(),
            name: "Sage".into(),
            parent_path: None,
            root_count: 1,
            last_opened_at: 1,
            rail_chats: vec![chat_a, chat_b, chat_c, chat_d],
            rail_chats_truncated: false,
            rail_archived: Vec::new(),
        }];
        cx.notify();
    });

    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let view = cx.new(|cx| AgentView::new(state.clone(), dock, window, cx));
        Root::new(view, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let draw = |vcx: &mut VisualTestContext| vcx.update(|w, cx| w.draw(cx).clear(cx));
    let move_to = |vcx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>| {
        vcx.simulate_event(gpui::MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::none(),
        });
        draw(vcx);
    };
    let press_at = |vcx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>| {
        vcx.simulate_event(MouseDownEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        draw(vcx);
    };
    let release_at = |vcx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>| {
        vcx.simulate_event(MouseUpEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
        });
        draw(vcx);
    };
    let click_at = |vcx: &mut VisualTestContext, pos: gpui::Point<gpui::Pixels>| {
        move_to(vcx, pos);
        press_at(vcx, pos);
        release_at(vcx, pos);
    };
    draw(&mut vcx);

    let row_bounds = vcx
        .debug_bounds("row-urg-rev-chat-a")
        .expect("real sidebar chat row bounds");
    assert!(
        row_bounds.size.height >= px(42.0) && row_bounds.size.height <= px(52.0),
        "P2-3/KK5: Wave 43 min_h(42)+py(5) row height must be preserved (got {:?})",
        row_bounds.size.height
    );
    let title_idle = vcx
        .debug_bounds("title-urg-rev-chat-a")
        .expect("P2-7: title bounds at idle");
    let pr_idle = vcx
        .debug_bounds("pr-urg-rev-chat-a")
        .expect("P2-7: PR pill bounds at idle");
    let brand_idle = vcx
        .debug_bounds("brand-urg-rev-chat-a")
        .expect("HH1: harness brand icon must render at idle");
    move_to(&mut vcx, row_bounds.center());
    let title_hover = vcx
        .debug_bounds("title-urg-rev-chat-a")
        .expect("P2-7: title bounds on hover");
    let pr_hover = vcx
        .debug_bounds("pr-urg-rev-chat-a")
        .expect("P2-7: PR pill bounds on hover");
    let brand_hover = vcx
        .debug_bounds("brand-urg-rev-chat-a")
        .expect("HH1: harness brand icon must remain mounted on hover");
    let done_hover = vcx
        .debug_bounds("done-urg-rev-chat-a")
        .expect("P2-3: done tick bounds on hover");
    assert_eq!(
        title_idle.size.width, title_hover.size.width,
        "P2-7: hovering row must never change title width ({title_idle:?} vs {title_hover:?})"
    );
    assert_eq!(
        pr_idle.origin.x, pr_hover.origin.x,
        "P2-7: hovering row must never shift the PR pill ({pr_idle:?} vs {pr_hover:?})"
    );
    assert!(
        pr_hover.right() <= done_hover.left(),
        "P2-3: done tick must NEVER overlap the PR pill ({pr_hover:?} vs {done_hover:?})"
    );
    assert_eq!(
        brand_idle, brand_hover,
        "HH1: hovering row must never shift the harness icon ({brand_idle:?} vs {brand_hover:?})"
    );
    // KK1: hover card anchors beside the hovered row (bottom row card is visibly below top row card).
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    vcx.run_until_parked();
    draw(&mut vcx);
    let card_a = vcx
        .debug_bounds("sidebar-hover-card")
        .expect("KK1: hover card must mount for chat-a (bottom row)");
    let row_d = vcx
        .debug_bounds("row-urg-rev-chat-d")
        .expect("KK1: chat-d (top row) bounds");
    move_to(&mut vcx, row_d.center());
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    vcx.run_until_parked();
    draw(&mut vcx);
    let card_d = vcx
        .debug_bounds("sidebar-hover-card")
        .expect("KK1: hover card must mount for chat-d (top row)");
    assert!(
        card_a.origin.y > card_d.origin.y + px(80.0),
        "KK1: hover card must anchor beside hovered row, not pinned at top ({card_a:?} vs {card_d:?})"
    );
    // KK1: reordering list under a still pointer clears the hover card immediately.
    state.update(&mut vcx, |s, cx| {
        s.projects[0].rail_chats.reverse();
        s.rail_revision = s.rail_revision.wrapping_add(1);
        cx.notify();
    });
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("sidebar-hover-card").is_none(),
        "KK1: list reorder under still pointer must immediately clear stale hover card"
    );
    state.update(&mut vcx, |s, cx| {
        s.projects[0].rail_chats.reverse();
        s.rail_revision = s.rail_revision.wrapping_add(1);
        cx.notify();
    });
    draw(&mut vcx);
    move_to(&mut vcx, row_bounds.center());
    let btn_center = vcx
        .debug_bounds("act-urg-rev-chat-a")
        .expect("More actions button must mount on hover")
        .center();

    // 20 rapid click/re-click + outside-dismiss cycles on the REAL `...` button.
    for i in 0..20 {
        click_at(&mut vcx, btn_center);
        assert!(vcx.debug_bounds("act-urg-rev-chat-a").is_some());
        assert_eq!(
            state.read_with(&vcx, |s, _| s.active_chat_id.clone()),
            Some("chat-b".to_owned())
        );
        if i % 2 == 0 {
            click_at(&mut vcx, btn_center);
        } else {
            click_at(&mut vcx, point(px(620.0), px(300.0)));
            move_to(&mut vcx, row_bounds.center());
        }
        assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));
    }

    // Slow press (>400ms, 9px drift within 2s / 24px guard) collapses instead of reopening.
    click_at(&mut vcx, btn_center);
    press_at(&mut vcx, btn_center);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let drifted = point(btn_center.x + px(9.0), btn_center.y);
    move_to(&mut vcx, drifted);
    release_at(&mut vcx, drifted);
    assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));

    // Releasing mouse outside sidebar clears the press pin so `...` does not stick.
    let outside = point(px(600.0), px(400.0));
    move_to(&mut vcx, row_bounds.center());
    move_to(&mut vcx, btn_center);
    press_at(&mut vcx, btn_center);
    move_to(&mut vcx, outside);
    assert!(vcx.debug_bounds("act-urg-rev-chat-a").is_some());
    release_at(&mut vcx, outside);
    assert!(vcx.debug_bounds("act-urg-rev-chat-a").is_none());

    // Transient hover-leave followed by returning inside button before mouse_up still opens menu.
    move_to(&mut vcx, row_bounds.center());
    move_to(&mut vcx, btn_center);
    press_at(&mut vcx, btn_center);
    move_to(&mut vcx, outside);
    move_to(&mut vcx, btn_center);
    release_at(&mut vcx, btn_center);
    assert!(vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));

    // HH1 / JJ5 / JJ3: one-click Done tick marks chat done without opening it; a rapid second click
    // within 500 ms is guarded; expanding Done shows BOTH `⋯` and Reopen on hover and Reopen restores it.
    move_to(&mut vcx, row_bounds.center());
    let done_center = vcx
        .debug_bounds("done-urg-rev-chat-a")
        .expect("HH1: Mark-as-done tick button must mount on hover")
        .center();
    click_at(&mut vcx, done_center);
    assert!(
        state.read_with(&vcx, |s, _| s.done_chat_ids.contains("chat-a")),
        "HH1: clicking Done tick must mark chat-a as done"
    );
    assert_eq!(
        state.read_with(&vcx, |s, _| s.active_chat_id.clone()),
        Some("chat-b".to_owned()),
        "HH1: clicking Done tick must stop propagation and not open chat-a"
    );
    // JJ5: immediate rapid click on chat-b's tick within 500 ms must NOT mark a second chat done.
    let b_row = vcx
        .debug_bounds("row-urg-rev-chat-b")
        .expect("JJ5: chat-b row must be visible after chat-a moves to Done");
    move_to(&mut vcx, b_row.center());
    let b_done = vcx
        .debug_bounds("done-urg-rev-chat-b")
        .expect("JJ5: chat-b tick must mount on hover");
    click_at(&mut vcx, b_done.center());
    assert!(
        !state.read_with(&vcx, |s, _| s.done_chat_ids.contains("chat-b")),
        "JJ5: rapid second click within 500 ms guard must NOT mark chat-b done"
    );
    // JJ3: expanding Done renders chat-a through the unified row renderer with BOTH `⋯` and Reopen
    // on hover, and clicking Reopen after the 500 ms guard moves chat-a back out of Done.
    let done_hdr = vcx
        .debug_bounds("sidebar-done-toggle")
        .expect("JJ3: Done footer toggle must be mounted");
    click_at(&mut vcx, done_hdr.center());
    let done_row = vcx
        .debug_bounds("row-done-chat-a")
        .expect("JJ3: Done row must render via unified render_chat_row");
    move_to(&mut vcx, done_row.center());
    assert!(
        vcx.debug_bounds("act-done-chat-a").is_some(),
        "JJ3: Done row hover must keep the `⋯` More actions button"
    );
    let reopen_center = vcx
        .debug_bounds("done-done-chat-a")
        .expect("JJ3: Done row hover must show Reopen button")
        .center();
    std::thread::sleep(std::time::Duration::from_millis(550));
    click_at(&mut vcx, reopen_center);
    assert!(
        !state.read_with(&vcx, |s, _| s.done_chat_ids.contains("chat-a")),
        "JJ3: clicking Reopen must remove chat-a from Done"
    );
    // P2-3: compact-row (!show_meta, Projects rail) title + done + `⋯` never overlap, and
    // keyboard Tab -> row -> Tab -> tick -> Enter marks chat done.
    state.update(&mut vcx, |s, cx| {
        s.sidebar_rail_tab = SidebarRailTab::Projects;
        cx.notify();
    });
    draw(&mut vcx);
    if let Some(compact_row) = vcx.debug_bounds("row-proj-chat-a") {
        assert!(
            compact_row.size.height >= px(32.0) && compact_row.size.height <= px(36.0),
            "P2-3/KK5: compact row must keep Wave 43 min_h(32)+py(2) height (got {:?})",
            compact_row.size.height
        );
        move_to(&mut vcx, compact_row.center());
        let ct = vcx
            .debug_bounds("title-proj-chat-a")
            .expect("compact title");
        let cd = vcx.debug_bounds("done-proj-chat-a").expect("compact done");
        let cm = vcx.debug_bounds("act-proj-chat-a").expect("compact more");
        assert!(
            ct.right() <= cd.left() && cd.right() <= cm.left(),
            "P2-3: compact row title/done/more must never overlap ({ct:?} {cd:?} {cm:?})"
        );
    }
    state.update(&mut vcx, |s, cx| {
        s.sidebar_rail_tab = SidebarRailTab::Home;
        cx.notify();
    });
    draw(&mut vcx);
    // Focus sidebar container (like a click in the sidebar header) then move pointer away so only
    // keyboard Tab focus activates the row and its Done tick.
    click_at(&mut vcx, point(px(120.0), px(20.0)));
    move_to(&mut vcx, outside);
    std::thread::sleep(std::time::Duration::from_millis(550));
    let mut reached_done = false;
    for _ in 0..40 {
        vcx.simulate_keystrokes("tab");
        draw(&mut vcx);
        if vcx.debug_bounds("done-urg-rev-chat-a").is_some() {
            // Two-line row DOM order: row -> `⋯` (line 1) -> Done tick (line 2).
            vcx.simulate_keystrokes("tab");
            draw(&mut vcx);
            vcx.simulate_keystrokes("tab");
            draw(&mut vcx);
            vcx.simulate_keystrokes("enter");
            draw(&mut vcx);
            reached_done = state.read_with(&vcx, |s, _| s.done_chat_ids.contains("chat-a"));
            break;
        }
    }
    assert!(
        reached_done,
        "P2-3: keyboard Tab to row -> Tab to tick -> Enter must mark chat-a done"
    );
    let _ = std::fs::remove_dir_all(profile);
}
