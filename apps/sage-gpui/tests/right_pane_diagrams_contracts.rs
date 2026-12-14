//! Black-box contract tests for Wave 8 Lane 4 (`w8-rightpane-diagrams`):
//! 1. Browser preview S-19: dynamic desktop viewport sizing, `prefers-color-scheme` CDP payload,
//!    and sensitive query/fragment/userinfo stripping before URLs enter agent prompts.
//! 2. Right pane S-20 & S-11: header active tab matches rendered body (`Home` over launcher,
//!    never only `Changes`), accurate toolbar tooltips, and non-focus-stealing artifact badges.
//! 3. Mermaid S-21: edge-label literal/unmatched quote stripping, Dark/Light high-contrast theme
//!    colors, and readable minimum scale floor on wide flowcharts.
//! 4. Terminal S-22: `Ctrl+V` and `Shift+Insert` intercepted for paste (never encoding `^V`),
//!    bracketed vs raw paste payloads, and project/generation authority enforcement.

use gpui::{Keystroke, Modifiers};
use sage_gpui::agent::artifact_surface::{
    build_right_pane_tabs, resolve_artifact_update_focus, right_pane_toolbar_tooltips,
};
use sage_gpui::browser::{
    compute_browser_viewport, desktop_viewport_needs_sync, emulated_color_scheme_params,
    prefers_color_scheme_value, sanitize_url_for_prompt,
};
use sage_gpui::mermaid::{
    MIN_READABLE_DIAGRAM_SCALE, compute_diagram_display_layout, diagram_theme_hex, render_mermaid,
};
use sage_gpui::state::RightPaneLens;
use sage_gpui::terminal::TerminalProjectAuthority;
use sage_gpui::terminal::vt_keys::{
    encode_keystroke_with_mode, is_paste_shortcut, wrap_bracketed_paste,
};
use sage_terminal::TerminalError;

#[test]
fn browser_viewport_theme_sync_and_prompt_url_hygiene_contracts() {
    // Dynamic desktop viewport follows rendered right-pane bounds instead of letterboxing at 1024x720.
    let (w, h, scale) = compute_browser_viewport(true, (1024, 720), Some((540.0, 860.0)), 100);
    assert_eq!((w, h, scale), (540, 860, 1.0));
    assert!(!desktop_viewport_needs_sync(Some((540, 860)), (542, 861)));
    assert!(desktop_viewport_needs_sync(Some((540, 860)), (620, 860)));

    // Emulated mobile/tablet presets ignore desktop container bounds.
    let (mw, mh, _) = compute_browser_viewport(false, (390, 844), Some((900.0, 900.0)), 100);
    assert_eq!((mw, mh), (390, 844));

    // CDP Emulation.setEmulatedMedia payload matches Light/Dark theme.
    assert_eq!(prefers_color_scheme_value(false), "light");
    assert_eq!(prefers_color_scheme_value(true), "dark");
    let light = emulated_color_scheme_params(false);
    assert_eq!(light["features"][0]["name"], "prefers-color-scheme");
    assert_eq!(light["features"][0]["value"], "light");
    let dark = emulated_color_scheme_params(true);
    assert_eq!(dark["features"][0]["value"], "dark");

    // Sensitive tokens, keys, secrets, auth codes, userinfo, and OAuth fragments are stripped.
    let dirty = "https://alice:pw@app.example.com/cb?tab=docs&token=tok123&api_key=k9&secret=s1&auth=a1&code=c42&page=2#access_token=abc";
    let clean = sanitize_url_for_prompt(dirty);
    assert_eq!(clean, "https://app.example.com/cb?tab=docs&page=2");
    for leaked in ["alice", "pw@", "tok123", "k9", "s1", "a1", "c42", "abc"] {
        assert!(
            !clean.contains(leaked),
            "leaked secret {leaked:?} in {clean}"
        );
    }
}

#[test]
fn right_pane_header_tooltips_and_non_focus_stealing_artifact_badge_contracts() {
    // When launcher (`NewTab`) is active while `Changes` is open in the background,
    // header MUST show active `Home` tab (never ONLY `Changes`).
    let launcher_tabs = build_right_pane_tabs(
        &[RightPaneLens::Changes],
        RightPaneLens::NewTab,
        None,
        None,
        false,
    );
    let active = launcher_tabs
        .iter()
        .find(|t| t.active)
        .expect("must have active header tab");
    assert_eq!(active.lens, RightPaneLens::NewTab);
    assert_eq!(active.label, "Home");
    assert!(
        launcher_tabs
            .iter()
            .any(|t| t.label == "Changes" && !t.active)
    );

    // Unread artifact badge renders on inactive Artifacts tab and clears when active.
    let preview_tabs = build_right_pane_tabs(
        &[RightPaneLens::Preview, RightPaneLens::Artifacts],
        RightPaneLens::Preview,
        None,
        Some("Example Domain"),
        true,
    );
    let art_tab = preview_tabs
        .iter()
        .find(|t| t.lens == RightPaneLens::Artifacts)
        .expect("artifacts tab");
    assert!(art_tab.has_unread_badge && !art_tab.active);

    // Toolbar tooltips are distinct and never say "Close" on `+` or expand.
    let tips = right_pane_toolbar_tooltips(false, false);
    assert_eq!(tips.new_tab, "New tab");
    assert_eq!(tips.expand, "Expand pane");
    assert_eq!(tips.close, "Close pane");
    assert_ne!(tips.new_tab, "Close");
    assert_ne!(tips.expand, "Close");
    assert_eq!(
        right_pane_toolbar_tooltips(true, true).expand,
        "Restore pane"
    );

    // Background artifact arrival never steals focus from Preview or Changes.
    for active_lens in [
        RightPaneLens::Preview,
        RightPaneLens::Changes,
        RightPaneLens::File,
    ] {
        let res = resolve_artifact_update_focus(true, active_lens, RightPaneLens::Artifacts, false);
        assert_eq!(res.next_lens, active_lens);
        assert!(res.mark_unread);
    }
    // Auto-opens when right pane was closed, on empty launcher, or on explicit click.
    for (prev_open, prev_lens, explicit) in [
        (false, RightPaneLens::Preview, false),
        (true, RightPaneLens::NewTab, false),
        (true, RightPaneLens::Preview, true),
    ] {
        let res =
            resolve_artifact_update_focus(prev_open, prev_lens, RightPaneLens::Artifacts, explicit);
        assert_eq!(res.next_lens, RightPaneLens::Artifacts);
        assert!(!res.mark_unread);
    }
}

#[test]
fn mermaid_quote_stripping_theme_contrast_and_readable_scale_floor_contracts() {
    let src = "\
flowchart TD
  M[main.rs] --> V[WorkbenchView]
  M --> S[WorkbenchState]
  V <-->|\"actions and updates\"| S
  S <--> |\"commands and events\"| B[BackendRuntime]
  V -->|unmatched quote\"| C[AgentView]
";
    let dark_hex = diagram_theme_hex(true);
    let dark = render_mermaid(src, true).expect("dark render");
    let dark_svg = String::from_utf8(dark.svg).expect("utf-8");
    for expected in [
        "actions and updates",
        "commands and events",
        "unmatched quote",
        dark_hex.node_fill.as_str(),
        dark_hex.node_border.as_str(),
        dark_hex.text.as_str(),
        dark_hex.edge.as_str(),
    ] {
        assert!(dark_svg.contains(expected), "dark SVG missing {expected:?}");
    }
    for forbidden in [
        "&quot;actions and updates&quot;",
        "&quot;commands and events&quot;",
        "unmatched quote&quot;",
        "\"commands and events\"",
    ] {
        assert!(
            !dark_svg.contains(forbidden),
            "dark SVG leaked literal quote {forbidden:?}"
        );
    }

    let light_hex = diagram_theme_hex(false);
    let light = render_mermaid(src, false).expect("light render");
    let light_svg = String::from_utf8(light.svg).expect("utf-8");
    for expected in [
        light_hex.node_fill.as_str(),
        light_hex.node_border.as_str(),
        light_hex.text.as_str(),
    ] {
        assert!(
            light_svg.contains(expected),
            "light SVG missing {expected:?}"
        );
    }
    // W22-L1: Edge labels and their theme-background pills must paint AFTER all nodes.
    let last_node_label = dark_svg
        .rfind("Runtime")
        .max(dark_svg.rfind("GPUI Shell"))
        .expect("node labels present");
    let first_edge_bg = dark_svg
        .find("class=\"edgeLabelBg\"")
        .expect("edge label pills must carry edgeLabelBg styling");
    let first_edge_lbl = dark_svg
        .find("<g class=\"edgeLabel\"")
        .expect("edge labels present");
    assert!(
        first_edge_bg > last_node_label && first_edge_lbl > last_node_label,
        "edge labels and pills must be hoisted after nodes so labels are never clipped under node boxes"
    );

    // Wide flowchart (2400x380) in 500px pane never shrinks below readable scale floor.
    let fit_wide = compute_diagram_display_layout(2400.0, 380.0, 476.0, 420.0, true, 1.0);
    assert!(fit_wide.effective_scale >= MIN_READABLE_DIAGRAM_SCALE);
    assert!(fit_wide.overflows_viewport);
    assert!(fit_wide.display_width >= 2400.0 * MIN_READABLE_DIAGRAM_SCALE - 1.0);

    // Explicit 100% view renders at true 1:1 intrinsic scale (not shrunken fit scale).
    let at_100 = compute_diagram_display_layout(2400.0, 380.0, 476.0, 420.0, false, 1.0);
    assert_eq!(
        (at_100.display_width, at_100.display_height),
        (2400.0, 380.0)
    );
}

#[test]
fn terminal_ctrl_v_shift_insert_paste_and_project_authority_contracts() {
    let plain = Modifiers::default();
    let ctrl = Modifiers {
        control: true,
        ..plain
    };
    let shift = Modifiers {
        shift: true,
        ..plain
    };
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..plain
    };
    let ks = |key: &str, modifiers: Modifiers| Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    };

    for paste in [ks("v", ctrl), ks("v", ctrl_shift), ks("insert", shift)] {
        assert!(is_paste_shortcut(&paste), "must recognize paste: {paste:?}");
        assert_eq!(
            encode_keystroke_with_mode(&paste, false),
            None,
            "paste shortcut must not forward raw control/VT bytes: {paste:?}"
        );
    }
    assert_eq!(
        wrap_bracketed_paste("dir\r\n", true),
        b"\x1b[200~dir\r\x1b[201~"
    );
    assert_eq!(wrap_bracketed_paste("dir\r\n", false), b"dir\r");

    // S-58: switching active project preserves Project A's live authority; only
    // explicit project removal or reload invalidates its prior generation.
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let scope_a = auth.current_scope().expect("scope a");
    assert!(auth.authorize(&scope_a.project, scope_a.generation).is_ok());

    let switched = auth
        .sync_project(Some("proj-b"))
        .expect("switched to proj-b");
    assert_eq!(switched.0.as_str(), "proj-b");
    assert!(auth.authorize(&scope_a.project, scope_a.generation).is_ok());
    let scope_b = auth.current_scope().expect("scope b");
    assert!(auth.authorize(&scope_b.project, scope_b.generation).is_ok());

    assert!(auth.remove_project("proj-a").is_some());
    assert_eq!(
        auth.authorize(&scope_a.project, scope_a.generation),
        Err(TerminalError::InvalidScope)
    );
    assert!(auth.authorize(&scope_b.project, scope_b.generation).is_ok());
}
