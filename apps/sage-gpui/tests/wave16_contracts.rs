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
use sage_gpui::agent::{InboxBucketStabilizer, InboxStatusBucket, is_safe_external_open_path};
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

    // A5 (A4): fail-closed allow-list rejects all dangerous / unknown / extension-less paths.
    for blocked in [
        "script.py",
        "gui.pyw",
        "native.dll",
        "shortcut.url",
        "macro.docm",
        "sheet.xlsm",
        "deck.pptm",
        "tool.jar",
        "saver.scr",
        "legacy.com",
        "app.hta",
        "job.wsf",
        "keys.reg",
        "pkg.appx",
        "pkg.msix",
        "run.exe",
        "run.ps1",
        "run.sh",
        "Makefile",
        "archive.unknownext",
    ] {
        assert!(
            !is_safe_external_open_path(blocked),
            "must NOT allow external open for {blocked}"
        );
    }
    for allowed in [
        "AGENTS.md",
        "src/lib.rs",
        "assets/logo.png",
        "docs/spec.pdf",
        "report.docx",
    ] {
        assert!(
            is_safe_external_open_path(allowed),
            "expected safe external open for {allowed}"
        );
    }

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
    use sage_gpui::popover::{PopoverAnchor, place_button_popover};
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
        let btn = PopoverAnchor::Button {
            left: 240.0,
            top: btn_y,
            right: 262.0,
            bottom: btn_y + 22.0,
        };
        let (left, top) = place_button_popover(btn, 232.0, 348.0, vw, vh, 40.0, 48.0);
        let menu_top_win = top + 40.0;
        let menu_bot_win = menu_top_win + 348.0;
        let overlaps_vert = menu_top_win < btn_y + 22.0 && menu_bot_win > btn_y;
        assert!(
            !overlaps_vert,
            "button-anchored menu overlapped trigger at {vw}x{vh} btn_y={btn_y}: menu=({menu_top_win}..{menu_bot_win})"
        );
        assert!(left >= 48.0 && left + 232.0 <= vw - 8.0);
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
    let chat_a = AgentRailChat {
        id: "chat-a".into(),
        title: "Run the shell command".into(),
        pinned: false,
        position: 0,
        status: None,
        updated_at: Some(1_700_000_000_000),
        finished_at: None,
        last_binding_id: None,
    };
    let chat_b = AgentRailChat {
        id: "chat-b".into(),
        title: "Active chat".into(),
        pinned: false,
        position: 1,
        status: None,
        updated_at: Some(1_700_000_000_100),
        finished_at: None,
        last_binding_id: None,
    };
    state.update(cx, |s, cx| {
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
        s.projects = vec![ProjectListItem {
            id: "proj-1".into(),
            name: "Sage".into(),
            parent_path: None,
            root_count: 1,
            last_opened_at: 1,
            rail_chats: vec![chat_a, chat_b],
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
    let draw = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    let move_to = |vcx: &mut VisualTestContext, pos: gpui::Point<gpui::Pixels>| {
        vcx.simulate_event(gpui::MouseMoveEvent {
            position: pos,
            pressed_button: None,
            modifiers: Modifiers::none(),
        });
        draw(vcx);
    };
    let click_at = |vcx: &mut VisualTestContext, pos: gpui::Point<gpui::Pixels>| {
        move_to(vcx, pos);
        vcx.simulate_event(MouseDownEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        draw(vcx);
        vcx.simulate_event(MouseUpEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
        });
        draw(vcx);
    };
    draw(&mut vcx);

    let row_bounds = vcx
        .debug_bounds("row-urg-rev-chat-a")
        .expect("real sidebar chat row bounds");
    move_to(&mut vcx, row_bounds.center());

    let btn_bounds = vcx
        .debug_bounds("act-urg-rev-chat-a")
        .expect("More actions button must mount on hover");
    let btn_center = btn_bounds.center();

    // 20 rapid click/re-click + outside-dismiss cycles on the REAL `...` button.
    for i in 0..20 {
        click_at(&mut vcx, btn_center);
        assert!(
            vcx.debug_bounds("act-urg-rev-chat-a").is_some(),
            "cycle {i}: More actions button must stay mounted while menu is open"
        );
        assert_eq!(
            state.read_with(&vcx, |s, _| s.active_chat_id.clone()),
            Some("chat-b".to_owned()),
            "cycle {i}: clicking `...` must never switch active chat"
        );
        if i % 2 == 0 {
            click_at(&mut vcx, btn_center);
            assert!(
                !vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)),
                "cycle {i}: second click on `...` must close its menu"
            );
        } else {
            let outside = point(px(620.0), px(300.0));
            click_at(&mut vcx, outside);
            assert!(
                !vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)),
                "cycle {i}: outside click must dismiss menu"
            );
            move_to(&mut vcx, row_bounds.center());
        }
    }

    // Also verify near-trigger outside dismiss (12px away, previously swallowed by 24px slop)
    // does not swallow a subsequent click on `...`.
    click_at(&mut vcx, btn_center);
    vcx.update(|_, cx| {
        assert!(PopoverDismissRegistry::dismiss_outside(
            "sidebar-pop-chat-chat-a",
            point(btn_center.x - px(12.0), btn_center.y),
            cx,
        ));
    });
    draw(&mut vcx);
    move_to(&mut vcx, row_bounds.center());
    click_at(&mut vcx, btn_center);
    assert!(
        vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)),
        "outside dismiss 12px away must not swallow clicking `...`"
    );

    // Hover-leave between mouse_down and mouse_up (tooltip/focus race) must not unmount `...`.
    move_to(&mut vcx, row_bounds.center());
    move_to(&mut vcx, btn_center);
    vcx.simulate_event(MouseDownEvent {
        position: btn_center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    draw(&mut vcx);
    move_to(&mut vcx, point(px(600.0), px(400.0)));
    assert!(
        vcx.debug_bounds("act-urg-rev-chat-a").is_some(),
        "More actions button must remain mounted while pressed even if hover leaves"
    );
    move_to(&mut vcx, btn_center);
    vcx.simulate_event(MouseUpEvent {
        position: btn_center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    draw(&mut vcx);
    assert!(
        vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)),
        "More actions menu must still open on mouse_up after transient hover leave"
    );
    let _ = std::fs::remove_dir_all(profile);
}
