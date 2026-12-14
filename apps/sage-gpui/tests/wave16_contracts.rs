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
