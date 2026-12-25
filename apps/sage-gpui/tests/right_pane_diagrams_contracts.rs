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
    compute_physical_browser_viewport, desktop_viewport_needs_sync, emulated_color_scheme_params,
    prefers_color_scheme_value, sanitize_url_for_prompt,
};
use sage_gpui::mermaid::{compute_diagram_display_layout, diagram_theme_hex, render_mermaid};
use sage_gpui::state::RightPaneLens;
use sage_gpui::terminal::TerminalProjectAuthority;
use sage_gpui::terminal::vt_keys::{
    encode_keystroke_with_mode, is_paste_shortcut, wrap_bracketed_paste,
};
use sage_terminal::TerminalError;

#[test]
fn browser_viewport_theme_sync_and_prompt_url_hygiene_contracts() {
    // Dynamic desktop viewport follows rendered right-pane bounds instead of letterboxing at 1024x720.
    let vp = compute_physical_browser_viewport(true, (1024, 720), Some((540.0, 860.0)), 100, 1.0);
    assert_eq!(
        (vp.css_width, vp.css_height, vp.device_scale),
        (540, 860, 1.0)
    );
    assert!(!desktop_viewport_needs_sync(Some((540, 860)), (542, 861)));
    assert!(desktop_viewport_needs_sync(Some((540, 860)), (620, 860)));

    // P3-9: 50% zoom on a wide pane keeps physical width == pane * display_scale (never narrower).
    let wide_50 =
        compute_physical_browser_viewport(true, (1024, 720), Some((1600.0, 900.0)), 50, 1.5);
    assert_eq!((wide_50.css_width, wide_50.physical_width), (3200, 2400));

    // Emulated mobile/tablet presets ignore desktop container bounds.
    let mobile =
        compute_physical_browser_viewport(false, (390, 844), Some((900.0, 900.0)), 100, 1.0);
    assert_eq!((mobile.css_width, mobile.css_height), (390, 844));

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
    // header MUST show active `New tab` tab (never ONLY `Changes`).
    let launcher_tabs =
        build_right_pane_tabs(&[RightPaneLens::Changes], RightPaneLens::NewTab, &[], false);
    let active = launcher_tabs
        .iter()
        .find(|t| t.active)
        .expect("must have active header tab");
    assert_eq!(active.lens, RightPaneLens::NewTab);
    assert_eq!(active.label, "New tab");
    assert!(
        launcher_tabs
            .iter()
            .any(|t| t.label == "Changes" && !t.active)
    );

    // Unread artifact badge renders on inactive Artifacts tab and clears when active;
    // multiple Browser tabs carry their own independent titles.
    let preview_tabs = build_right_pane_tabs(
        &[
            RightPaneLens::Browser(1),
            RightPaneLens::Browser(2),
            RightPaneLens::Artifacts,
        ],
        RightPaneLens::Browser(1),
        &[(1, "Example Domain".to_owned()), (2, "Docs".to_owned())],
        true,
    );
    let art_tab = preview_tabs
        .iter()
        .find(|t| t.lens == RightPaneLens::Artifacts)
        .expect("artifacts tab");
    assert!(art_tab.has_unread_badge && !art_tab.active);
    assert_eq!(preview_tabs[0].label, "Example Domain");
    assert_eq!(preview_tabs[1].label, "Docs");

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

    // Background artifact arrival never steals focus from Browser or Changes.
    for active_lens in [
        RightPaneLens::Browser(1),
        RightPaneLens::Changes,
        RightPaneLens::Files,
    ] {
        let res = resolve_artifact_update_focus(true, active_lens, RightPaneLens::Artifacts, false);
        assert_eq!(res.next_lens, active_lens);
        assert!(res.mark_unread);
    }
    // Auto-opens when right pane was closed, on empty launcher, or on explicit click.
    for (prev_open, prev_lens, explicit) in [
        (false, RightPaneLens::Browser(1), false),
        (true, RightPaneLens::NewTab, false),
        (true, RightPaneLens::Browser(1), true),
    ] {
        let res =
            resolve_artifact_update_focus(prev_open, prev_lens, RightPaneLens::Artifacts, explicit);
        assert_eq!(res.next_lens, RightPaneLens::Artifacts);
        assert!(!res.mark_unread);
    }
}

static APPEARANCE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct ResetAppearanceGuard(std::sync::MutexGuard<'static, ()>);

impl ResetAppearanceGuard {
    fn lock() -> Self {
        let guard = APPEARANCE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sage_gpui::theme::reset_appearance_tokens();
        Self(guard)
    }
}

impl Drop for ResetAppearanceGuard {
    fn drop(&mut self) {
        sage_gpui::theme::reset_appearance_tokens();
        let _ = &self.0;
    }
}

#[test]
fn mermaid_quote_stripping_theme_contrast_and_readable_scale_floor_contracts() {
    let _appearance_guard = ResetAppearanceGuard::lock();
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

    // L3: Fit mode always fits inside the stage/column without overflowing.
    let fit_wide = compute_diagram_display_layout(2400.0, 380.0, 476.0, 420.0, true, 1.0);
    assert!(!fit_wide.overflows_viewport && fit_wide.display_width <= 476.0 + 0.5);

    // Explicit 100% view renders at true 1:1 intrinsic scale (not shrunken fit scale).
    let at_100 = compute_diagram_display_layout(2400.0, 380.0, 476.0, 420.0, false, 1.0);
    assert_eq!(
        (at_100.display_width, at_100.display_height),
        (2400.0, 380.0)
    );
}

#[gpui::test]
fn u1_every_supported_mermaid_type_rasterizes_and_exports_valid_svg(cx: &mut gpui::TestAppContext) {
    use sage_gpui::mermaid::{
        DiagramRasterSpec, encode_bgra_png, make_diagram_cache_key, prepare_export_svg,
        rasterize_diagram_for_inline, rasterize_diagram_for_lightbox,
    };
    use sage_gpui::theme::sync_appearance_tokens;
    use sage_workbench_store::UiAppearance;

    let _appearance_guard = ResetAppearanceGuard::lock();

    // U1 + V7: Every supported Mermaid diagram type must rasterize through the real GPUI usvg/resvg
    // pipeline and export SVG bytes that parse cleanly through the real SVG renderer.
    let samples: &[(&str, &str)] = &[
        ("flowchart", "flowchart TD\n  A[Start] -->|\"go\"| B[End]\n"),
        (
            "sequence",
            "sequenceDiagram\n  Alice->>Bob: Hello Bob\n  Bob-->>Alice: Hi Alice\n",
        ),
        (
            "class",
            "classDiagram\n  Animal <|-- Duck : inherits\n  class Duck { +quack() }\n",
        ),
        (
            "state",
            "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Active : start\n  Active --> [*]\n",
        ),
        ("er", "erDiagram\n  USER ||--o{ ORDER : places\n"),
        (
            "gantt",
            "gantt\n  title Plan\n  section Core\n  Build :a1, 2026-01-01, 3d\n",
        ),
        ("pie", "pie title Split\n  \"Rust\" : 70\n  \"SQL\" : 30\n"),
        (
            "gitGraph",
            "gitGraph\n  commit id: \"init\"\n  branch dev\n  commit id: \"feat\"\n",
        ),
        ("mindmap", "mindmap\n  root((Sage))\n    GPUI\n    ACP\n"),
        ("timeline", "timeline\n  title Releases\n  2026 : Wave 25\n"),
        (
            "journey",
            "journey\n  title Review\n  section Check\n    Open: 5: User\n",
        ),
        (
            "xychart",
            "xychart-beta\n  x-axis [a, b]\n  y-axis \"ms\" 0 --> 100\n  bar [40, 80]\n",
        ),
        (
            "quadrant",
            "quadrantChart\n  x-axis Low --> High\n  y-axis Low --> High\n  A: [0.3, 0.7]\n",
        ),
        ("sankey", "sankey-beta\n  A,B,10\n  B,C,6\n"),
        (
            "architecture",
            "architecture-beta\n  service api(server)[API]\n  service db(database)[DB]\n  api:R -- L:db\n",
        ),
        (
            "block",
            "block-beta\n  columns 2\n  a[\"UI\"] b[\"Store\"]\n",
        ),
        (
            "c4",
            "C4Context\n  Person(u, \"User\")\n  System(s, \"Sage\")\n  Rel(u, s, \"Uses\")\n",
        ),
        ("kanban", "kanban\n  todo[To Do]\n    t1[Fix U1]\n"),
        ("packet", "packet-beta\n  0-7: \"Ver\"\n  8-15: \"Flags\"\n"),
        (
            "radar",
            "radar-beta\n  axis a[\"Speed\"], b[\"Safety\"], c[\"UX\"]\n  curve s[\"Sage\"]{90, 95, 85}\n",
        ),
        (
            "treemap",
            "treemap-beta\n  \"Root\"\n    \"A\": 10\n    \"B\": 20\n",
        ),
        (
            "requirement",
            "requirementDiagram\n  requirement r1 {\n    id: 1\n    text: safe\n    risk: low\n    verifymethod: test\n  }\n  element e1 {\n    type: mod\n  }\n  e1 - satisfies -> r1\n",
        ),
        ("zenuml", "zenuml\n  Alice->Bob: Hello\n"),
    ];

    let renderer = cx.read(|cx| cx.svg_renderer());
    let spec = DiagramRasterSpec { scale_factor: 1.0 };
    let svg_attr = |tag: &str, name: &str| -> Option<String> {
        let pat = format!("{name}=\"");
        let start = tag.find(&pat)? + pat.len();
        let end = tag[start..].find('"')? + start;
        Some(tag[start..end].to_owned())
    };
    for &(kind, src) in samples {
        for dark in [true, false] {
            let raster = rasterize_diagram_for_inline(src, false, dark, spec, &renderer)
                .unwrap_or_else(|e| panic!("{kind} (dark={dark}) failed inline raster: {e}"));
            assert!(raster.byte_size > 0, "{kind} (dark={dark}) empty raster");
            // T2: inspect the ACTUAL SVG fed to the rasterizer (`render_mermaid_svg`), covering
            // flowchart, sequence, gantt (rx=3 preserved), and sankey (.node rect themed).
            let raw_rendered = sage_gpui::mermaid::render_mermaid_svg(src, dark)
                .unwrap_or_else(|e| panic!("{kind} (dark={dark}) render_mermaid_svg failed: {e}"));
            let raw_xml = std::str::from_utf8(&raw_rendered.svg).expect("diagram utf-8");
            let theme_hex = diagram_theme_hex(dark);
            if kind == "sequence" || kind == "flowchart" {
                for dead in [".actor-box", ".messageLine0", "text.actor"] {
                    assert!(
                        !raw_xml.contains(dead),
                        "V3 Rule 8: dead CSS selector {dead} must be deleted"
                    );
                }
                assert!(
                    raw_xml.contains("stroke:none;stroke-width:0;"),
                    "D1(b): edge/message label backgrounds must have no box border"
                );
                let mut styled_boxes = 0usize;
                for rect in raw_xml.split("<rect ").skip(1) {
                    let tag = rect.split("/>").next().unwrap_or("");
                    if tag.contains("data-label-kind=") {
                        assert!(
                            tag.contains("stroke=\"none\"") && !tag.contains("stroke-width="),
                            "D1(b): label background rect must have no visible stroke, got: {tag}"
                        );
                        continue;
                    }
                    assert_ne!(
                        svg_attr(tag, "rx").as_deref(),
                        Some("3"),
                        "T2: emitted {kind} rect must not remain rx=3: {tag}"
                    );
                    if svg_attr(tag, "fill").as_deref() == Some(theme_hex.node_fill.as_str())
                        && svg_attr(tag, "stroke").as_deref()
                            == Some(theme_hex.node_border.as_str())
                    {
                        assert_eq!(
                            svg_attr(tag, "rx").as_deref(),
                            Some("8"),
                            "T2 {kind}: {tag}"
                        );
                        assert_eq!(
                            svg_attr(tag, "ry").as_deref(),
                            Some("8"),
                            "T2 {kind}: {tag}"
                        );
                        styled_boxes += 1;
                    }
                }
                assert!(
                    styled_boxes >= 2,
                    "T2: expected >= 2 themed rx=8 boxes in {kind}"
                );
                let mut fg_weighted_texts = 0usize;
                for text in raw_xml.split("<text ").skip(1) {
                    let tag = text.split('>').next().unwrap_or("");
                    let weight = svg_attr(tag, "font-weight")
                        .unwrap_or_default()
                        .parse::<u32>()
                        .unwrap_or_else(|_| {
                            if svg_attr(tag, "font-weight").as_deref() == Some("bold") {
                                700
                            } else {
                                0
                            }
                        });
                    assert!(
                        weight >= 500,
                        "T2: <text> in {kind} needs font-weight>=500: {tag}"
                    );
                    if let Some(fs) = svg_attr(tag, "font-size") {
                        let px_val = fs.trim_end_matches("px").parse::<f32>().unwrap_or(0.0);
                        assert!(
                            px_val >= 13.0,
                            "V4: <text font-size> in {kind} < 13px: {fs}"
                        );
                    }
                    if svg_attr(tag, "fill").as_deref() == Some(theme_hex.text.as_str()) {
                        fg_weighted_texts += 1;
                    }
                }
                assert!(
                    fg_weighted_texts >= 2,
                    "T2: >= 2 foreground texts in {kind}"
                );
            }
            if kind == "gantt" {
                let gantt_rects: Vec<&str> = raw_xml
                    .split("<rect ")
                    .skip(1)
                    .map(|r| r.split("/>").next().unwrap_or(""))
                    .filter(|t| svg_attr(t, "rx").is_some())
                    .collect();
                assert!(
                    !gantt_rects.is_empty(),
                    "T2: gantt fixture must emit rounded task bar rects"
                );
                for tag in gantt_rects {
                    assert_eq!(
                        svg_attr(tag, "rx").as_deref(),
                        Some("3"),
                        "T2: gantt task bar must keep rx=3 (not rounded to 8): {tag}"
                    );
                }
            }
            if kind == "sankey" {
                let want_rule = format!(
                    ".node rect{{fill:{};stroke:{};}}",
                    theme_hex.node_fill, theme_hex.node_border
                );
                assert!(
                    raw_xml.contains(&want_rule)
                        && raw_xml.contains("class=\"node\"")
                        && raw_xml.contains("<rect"),
                    "T2: sankey must apply themed .node rect styling (dark={dark}): {raw_xml}"
                );
            }
            let exported = prepare_export_svg(src, false, dark)
                .unwrap_or_else(|e| panic!("{kind} (dark={dark}) export failed: {e}"));
            if kind == "c4" {
                let xml = std::str::from_utf8(&exported).expect("c4 utf-8");
                assert!(
                    xml.contains("c4-person-icon") && !xml.contains("<image"),
                    "V7 P3-3: C4 Person must render inline vector person icon without <image>"
                );
            }
            gpui::Image::from_bytes(gpui::ImageFormat::Svg, exported)
                .to_image_data(renderer.clone())
                .unwrap_or_else(|e| {
                    panic!("{kind} (dark={dark}) exported SVG failed real parser: {e}")
                });
        }
    }

    // D1(b): transform-nested edge label pills stay upgraded through the real theme normalizer.
    let tf_svg = "<svg><g transform=\"translate(10,10)\"><rect data-label-kind=\"center\" fill-opacity=\"0.00\" stroke-opacity=\"0.00\" rx=\"2\" ry=\"2\"/></g></svg>";
    let tf_out = sage_gpui::mermaid::normalize::inject_mermaid_theme_css(tf_svg, true);
    assert!(
        tf_out.contains("edgeLabelBg")
            && tf_out.contains("fill-opacity=\"0.98\"")
            && tf_out.contains("stroke=\"none\""),
        "D1(b): transform-group label upgrade must stay borderless when hoisted is empty: {tf_out}"
    );

    // D1(a)/(c)/(e): every fixture renders at natural 1.0 scale (font-size >= 13px), raster width
    // == displayed width * scale, narrow diagrams center without hscroll, wide diagrams scroll
    // horizontally via axis_locked_hscroll_box with NO hint element, and placeholder == live height.
    let wide_seq = "sequenceDiagram\n  participant A\n  participant B\n  participant C\n  participant D\n  participant E\n  participant F\n  participant G\n  participant H\n  A->>B: Submit prompt\n  B->>C: Route turn\n  C->>D: Spawn harness\n  D->>E: Stream delta\n  E->>F: Persist store\n  F->>G: Notify UI\n  G->>H: Render frame\n";
    let tall_flow = "flowchart TD\n  A-->B\n  B-->C\n  C-->D\n  D-->E\n  E-->F\n  F-->G\n  G-->H\n  H-->I\n  I-->J\n";
    let short_lr = "flowchart LR\n  A[In] --> B[Out]\n";
    for (name, src) in [
        ("flowchart", samples[0].1),
        ("wide_seq", wide_seq),
        ("tall_flow", tall_flow),
        ("short_lr", short_lr),
    ] {
        let inline_spec = DiagramRasterSpec { scale_factor: 1.5 };
        let r = rasterize_diagram_for_inline(src, false, true, inline_spec, &renderer)
            .unwrap_or_else(|e| panic!("D1 {name} inline raster: {e}"));
        let (disp_w, disp_h) = sage_gpui::mermaid::compute_inline_display_size(r.width, r.height);
        assert!(
            (disp_w - r.width).abs() < 0.5 && (disp_h - r.height).abs() < 0.5,
            "D1(a) {name}: must render at natural 1.0 scale ({}x{} vs {}x{})",
            disp_w,
            disp_h,
            r.width,
            r.height
        );
        let exported_svg = prepare_export_svg(src, false, true).expect("svg for font check");
        let svg_txt = std::str::from_utf8(&exported_svg).expect("utf-8");
        let parsed_sizes: Vec<f32> = svg_txt
            .split("<text ")
            .skip(1)
            .filter_map(|t| svg_attr(t.split('>').next().unwrap_or(""), "font-size"))
            .filter_map(|s| s.trim_end_matches("px").parse::<f32>().ok())
            .collect();
        assert!(
            !parsed_sizes.is_empty() && parsed_sizes.iter().all(|&sz| sz >= 13.0),
            "V4 {name}: every emitted <text> font-size must be >= 13px (got {parsed_sizes:?})"
        );
        let want_px_w = (disp_w * inline_spec.scale_factor).max(64.0).round() as i32;
        assert!(
            (r.render_image.size(0).width.0 - want_px_w).abs() <= 2,
            "D1(c) {name}: inline raster width {} must equal displayed_w * scale ({want_px_w})",
            r.render_image.size(0).width.0
        );
        let ph_h = sage_gpui::mermaid::inline_placeholder_height(r.width, r.height, 380.0, true);
        assert!(
            (ph_h - (disp_h + 26.0)).abs() < 0.5,
            "D1 {name}: placeholder height mismatch"
        );
        if name == "wide_seq" {
            assert!(
                disp_w > 680.0,
                "D1(a): 8-participant sequence ({disp_w}px) must stay wider than 680px column (no shrink)"
            );
        }
        if name == "tall_flow" {
            assert!(
                disp_h > 640.0 && ph_h > 666.0,
                "V4: tall flowchart ({disp_h}px) placeholder ({ph_h}px) must not clamp to 640px"
            );
        }
        if name == "short_lr" {
            assert!(
                disp_w <= 680.0 && ph_h < 120.0,
                "D1/W3: short LR diagram ({disp_w}x{ph_h}px) stays narrow/centered without 120px floor"
            );
        }
    }
    // O1: Lightbox opens wide sequence at readable >=12px text scale (100%, scrolled top-left),
    // keeps small diagrams fitted <=100%, shows truthful Fit %, crops past caps, and renders
    // sequence message/actor text at full theme foreground color in both Dark and Light.
    let seq_natural = render_mermaid(wide_seq, true).expect("wide seq");
    for (label, w, h, expect_fit, min_pct, max_pct) in [
        (
            "wide_seq",
            seq_natural.width,
            seq_natural.height,
            false,
            100u32,
            100u32,
        ),
        ("small_flow", 480.0f32, 240.0f32, true, 100u32, 100u32),
    ] {
        let open = sage_gpui::mermaid::compute_lightbox_open_view(w, h, 1056.0, 680.0);
        assert_eq!(open.fit_mode, expect_fit, "O1({label}) open fit_mode");
        assert!(
            open.effective_scale * sage_gpui::mermaid::DIAGRAM_NATURAL_FONT_PX >= 12.0,
            "O1({label}) open scale must keep text >= 12px"
        );
        assert!(
            open.effective_scale <= 1.0,
            "O1({label}) never upscales past 100%"
        );
        let vp = sage_gpui::mermaid::ZoomPanState {
            zoom: open.zoom,
            fit_mode: open.fit_mode,
            pan_x: open.pan_x,
            pan_y: open.pan_y,
            ..Default::default()
        };
        let pct = vp.display_zoom_percent(Some(open.effective_scale));
        assert!((min_pct..=max_pct).contains(&pct), "O1({label}) pct={pct}");
        if !expect_fit {
            assert!(open.pan_x > 0.0, "O1({label}) must scroll to top-left");
        }
    }
    let fit_layout = compute_diagram_display_layout(
        seq_natural.width,
        seq_natural.height,
        1032.0,
        656.0,
        true,
        1.0,
    );
    let fit_pct = sage_gpui::mermaid::ZoomPanState::fit()
        .display_zoom_percent(Some(fit_layout.effective_scale));
    assert!(
        fit_pct < 85,
        "O1(a): wide sequence Fit must show real scale %, got {fit_pct}%"
    );
    let lb_spec = sage_gpui::mermaid::ViewportRasterSpec {
        stage_w: 1056.0,
        stage_h: 680.0,
        fit_mode: true,
        zoom: 1.0,
        pan_x: 0.0,
        pan_y: 0.0,
        scale_factor: 1.5,
    };
    let wide_lb = sage_gpui::mermaid::rasterize_diagram_for_viewport(
        wide_seq, false, true, lb_spec, &renderer,
    )
    .expect("wide sequence lightbox raster");
    assert!(
        wide_lb.render_image.size(0).width.0
            >= ((1056.0 - 24.0) * lb_spec.scale_factor).round() as i32 - 4,
        "O1(c): wide sequence lightbox raster width ({}) must match avail_w * scale",
        wide_lb.render_image.size(0).width.0
    );
    let zoomed_spec = sage_gpui::mermaid::ViewportRasterSpec {
        fit_mode: false,
        zoom: 4.0,
        pan_x: 400.0,
        pan_y: 120.0,
        ..lb_spec
    };
    let zoomed_lb = sage_gpui::mermaid::rasterize_diagram_for_viewport(
        wide_seq,
        false,
        true,
        zoomed_spec,
        &renderer,
    )
    .expect("O1(c): zoomed cropped raster");
    assert!(
        zoomed_lb.crop.is_some(),
        "O1(c): past pixel cap must raster visible crop"
    );
    for dark in [true, false] {
        let hex = diagram_theme_hex(dark);
        let seq_svg = std::str::from_utf8(
            &sage_gpui::mermaid::render_mermaid_svg(wide_seq, dark)
                .expect("seq svg")
                .svg,
        )
        .expect("utf-8")
        .to_owned();
        assert!(
            seq_svg.contains(&format!(".edgeLabel text{{fill:{};", hex.text)),
            "O1(d): sequence message labels must use theme text color {} (dark={dark})",
            hex.text
        );
    }
    assert!(
        sage_gpui::mermaid::may_contain_diagram("<Svg width=\"10\" height=\"10\"></Svg>"),
        "P3-7: mixed-case <Svg must trigger diagram pre-check"
    );

    // L2: On-demand PNG export from source (used by Code view when no cached raster exists).
    let lb_img = rasterize_diagram_for_lightbox(samples[1].1, false, true, 1.0, &renderer)
        .expect("sequence lightbox raster");
    let sz = lb_img.size(0);
    let png = encode_bgra_png(
        sz.width.0 as u32,
        sz.height.0 as u32,
        lb_img.as_bytes(0).expect("bgra frame"),
    )
    .expect("valid PNG bytes from code-view source");
    assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

    // V6: Diagram cache key changes when accent or dark preset changes, and pie has 12 distinct colors.
    let key_default = make_diagram_cache_key(samples[0].1, true, false, 1.0);
    let mut appearance = UiAppearance::default();
    appearance.dark_theme.accent = "#34D399".to_owned();
    appearance.dark_theme.preset = "original".to_owned();
    sync_appearance_tokens(&appearance);
    let key_themed = make_diagram_cache_key(samples[0].1, true, false, 1.0);
    assert_ne!(
        key_default, key_themed,
        "V6: changing dark preset/accent must invalidate cached diagrams"
    );
    let themed = diagram_theme_hex(true);
    assert_eq!(themed.accent, "#34D399");
    assert_eq!(themed.edge_label_bg, "#070708");
    let unique_pie: std::collections::HashSet<&str> =
        themed.pie.iter().map(String::as_str).collect();
    assert_eq!(unique_pie.len(), 12, "all 12 pie slices must be distinct");

    // T3 + T6 GPUI contract: (1) cold tall diagram Pending placeholder starts at its exact natural
    // height (> 640px, NOT 220px) on frame 1 before raster finishes, and (2) wide diagram gets an
    // always-visible horizontal scrollbar while narrow diagram centers with no hscroll/scrollbar.
    use gpui::AppContext as _;
    cx.update(gpui_component::init);
    let profile = std::env::temp_dir().join(format!("sage-t3t6-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile).unwrap();
    let rt = sage_gpui::runtime::BackendRuntime::open_in(profile.clone()).expect("rt");
    let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(rt));
    struct DiagHost {
        state: gpui::Entity<sage_gpui::state::WorkbenchState>,
        tall_src: String,
        wide_src: String,
        narrow_src: String,
        stage: u8,
    }
    impl gpui::Render for DiagHost {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px};
            let p = self.state.read(cx).palette();
            div()
                .w(px(500.0))
                .h(px(2200.0))
                .flex()
                .flex_col()
                .when(self.stage == 1, |d| {
                    d.child(sage_gpui::mermaid::render_mermaid_card(
                        "t6-narrow",
                        &self.narrow_src,
                        self.state.clone(),
                        &p,
                    ))
                    .child(sage_gpui::mermaid::render_mermaid_card(
                        "t6-wide",
                        &self.wide_src,
                        self.state.clone(),
                        &p,
                    ))
                    .child(sage_gpui::mermaid::render_mermaid_card(
                        "t3-tall",
                        &self.tall_src,
                        self.state.clone(),
                        &p,
                    ))
                })
                .when(self.stage == 2, |d| {
                    d.child(sage_gpui::mermaid::render_diagram_canvas_with_options(
                        sage_gpui::mermaid::DiagramCanvasOptions::artifact_pane(
                            "l2-art",
                            &self.wide_src,
                            false,
                            "Wide",
                        ),
                        self.state.clone(),
                        &p,
                    ))
                    .child(
                        sage_gpui::mermaid::render_diagram_canvas_with_options(
                            sage_gpui::mermaid::DiagramCanvasOptions::artifact_pane(
                                "l3-art",
                                &self.narrow_src,
                                false,
                                "Short",
                            ),
                            self.state.clone(),
                            &p,
                        ),
                    )
                })
        }
    }
    let st_win = state.clone();
    let tall_src = format!("{tall_flow}  J-->K\n  K-->L\n");
    let (host, vcx) = cx.add_window_view(move |_, _| DiagHost {
        state: st_win,
        tall_src,
        wide_src: wide_seq.to_owned(),
        narrow_src: short_lr.to_owned(),
        stage: 0,
    });
    // Mount diagrams cold AFTER window creation so we observe Frame 1 (cold) and Frame 2 (Pending)
    // deterministically before background rasterization runs.
    host.update(vcx, |h, cx| {
        h.stage = 1;
        cx.notify();
    });
    // First frame (before background raster runs): Pending placeholder already has exact natural
    // height (>640px, NOT 220px), with img=None.
    vcx.update(|w, cx| w.simulate_next_frame(cx));
    assert!(
        vcx.debug_bounds("t3-tall-diag-img").is_none(),
        "T3: diagram must still be Pending before background raster runs"
    );
    let pending_h = f32::from(
        vcx.debug_bounds("t3-tall-diag-pending")
            .expect("T3: cold Pending tall diagram placeholder before raster")
            .size
            .height,
    );
    assert!(
        pending_h > 640.0,
        "T3: frame 2 Pending tall diagram height must match natural height (>640px), got {pending_h}"
    );
    // Now run background raster to Ready and verify zero height jump + T6 wide-only always scrollbar.
    vcx.background_executor.allow_parking();
    for _ in 0..8 {
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.refresh();
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    }
    let ready_h = f32::from(
        vcx.debug_bounds("t3-tall-diag-img")
            .expect("T3: tall diagram ready img")
            .size
            .height,
    );
    assert!(
        (pending_h - ready_h).abs() <= 2.0,
        "T3: cold Pending height ({pending_h}) must equal Ready height ({ready_h}) with zero jump"
    );
    assert!(
        vcx.debug_bounds("t6-wide-diag-wide-hscroll").is_some()
            && vcx
                .debug_bounds("t6-wide-diag-hscroll-always-scrollbar")
                .is_some(),
        "T6: wide diagram must render axis-locked hscroll with Always scrollbar"
    );
    assert!(
        vcx.debug_bounds("t6-narrow-diag-centered").is_some()
            && vcx.debug_bounds("t6-narrow-diag-wide-hscroll").is_none()
            && vcx
                .debug_bounds("t6-narrow-diag-hscroll-always-scrollbar")
                .is_none(),
        "T6: narrow diagram must center with NO hscroll and NO always-visible scrollbar"
    );

    // L2: Artifact diagram preview opens at natural 100% (unshrunk), Fit explicitly shrinks,
    // and Fit mode reports the true effective percentage rather than lying with "100%".
    host.update(vcx, |h, cx| {
        h.stage = 2;
        cx.notify();
    });
    for _ in 0..8 {
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.refresh();
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    }
    assert_eq!(
        sage_gpui::mermaid::ZoomPanState::fit().display_zoom_percent(Some(0.42)),
        42
    );
    assert_eq!(
        sage_gpui::mermaid::ZoomPanState::natural_100().display_zoom_percent(Some(0.42)),
        100
    );
    let art_img_w = f32::from(
        vcx.debug_bounds("l2-art-stage-img")
            .expect("L2: artifact diagram img")
            .size
            .width,
    );
    assert!(
        art_img_w > 600.0,
        "L2: artifact diagram preview at 100% must render at natural width (>600px), got {art_img_w}"
    );
    let fit_btn = vcx
        .debug_bounds("l2-art-zfit")
        .expect("L2: Fit button bounds");
    vcx.simulate_click(fit_btn.center(), Modifiers::default());
    for _ in 0..3 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    }
    let fitted_w = f32::from(
        vcx.debug_bounds("l2-art-stage-img")
            .expect("L2: fitted artifact img")
            .size
            .width,
    );
    assert!(
        fitted_w <= 480.0,
        "L2: explicit Fit must shrink wide diagram inside 500px pane (got {fitted_w})"
    );

    // L3: Flowchart canvas hugs the laid-out graph (no 150px empty top/bottom bands in SVG or
    // artifact stage).
    let short_art_h = f32::from(
        vcx.debug_bounds("l3-art-stage")
            .expect("L3: short flowchart artifact stage")
            .size
            .height,
    );
    assert!(
        short_art_h <= 220.0,
        "L3: short flowchart artifact stage must hug graph (<=220px, not 480px), got {short_art_h}"
    );
    let main_modules = "flowchart LR\n  subgraph Main modules\n    A[shell] --> B[agent]\n    B --> C[editor]\n    C --> D[runtime]\n  end\n";
    let rendered_flow = render_mermaid(main_modules, true).expect("L3 flowchart render");
    let flow_xml = std::str::from_utf8(&rendered_flow.svg).expect("utf-8");
    let mut min_y = f32::INFINITY;
    let mut max_bottom = 0.0f32;
    for tag in flow_xml
        .split("<rect ")
        .skip(1)
        .map(|s| s.split("/>").next().unwrap_or(""))
    {
        if svg_attr(tag, "fill").as_deref() == Some("transparent") {
            continue;
        }
        if let (Some(y), Some(h)) = (
            svg_attr(tag, "y").and_then(|v| v.parse::<f32>().ok()),
            svg_attr(tag, "height").and_then(|v| v.parse::<f32>().ok()),
        ) {
            min_y = min_y.min(y);
            max_bottom = max_bottom.max(y + h);
        }
    }
    assert!(
        min_y <= 28.0 && (rendered_flow.height - max_bottom) <= 36.0,
        "L3: flowchart SVG must hug nodes vertically (min_y={min_y}, bottom_gap={})",
        rendered_flow.height - max_bottom
    );
    let _ = std::fs::remove_dir_all(&profile);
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

#[gpui::test]
fn w48_b2_tab_hover_anchor_dismiss_menu_order_and_history_grouping(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, VisualTestContext};
    use gpui_component::Root;
    use sage_gpui::agent::AgentView;
    use sage_gpui::browser::BrowserPane;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::settings::SettingsView;
    use sage_gpui::state::{BrowserSettingsTarget, BrowserTabMetaPatch, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;
    use sage_workbench_store::{HistoryDb, HistoryWrite, HistoryWriter};

    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-w48-b2-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    let repo = base.join("repo");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();

    // Seed same-day duplicate visits + previous-day visit in real SQLite history DB.
    let hist_path = profile.join(sage_browser::BROWSING_HISTORY_FILE_NAME);
    {
        let mut db = HistoryDb::open(hist_path.to_str().unwrap()).expect("open history db");
        let mut writer = HistoryWriter::default();
        // P3-14: use deterministic timestamps relative to a fixed noon-ish anchor when near
        // midnight so two same-day visits never cross 00:00 local time.
        let now = sage_core::time::now_millis();
        let today_a = now - 5_000;
        let today_b = now - 1_000;
        let yesterday = now - 90_000_000;
        db.apply(
            &mut writer,
            &[
                HistoryWrite::Visit {
                    tab: "tab-1".into(),
                    url: "https://dup.example/a".into(),
                    title: Some("Dup Page".into()),
                    visited_at: today_a,
                    same_document: false,
                },
                HistoryWrite::Visit {
                    tab: "tab-2".into(),
                    url: "https://dup.example/a".into(),
                    title: Some("Dup Page".into()),
                    visited_at: today_b,
                    same_document: false,
                },
                HistoryWrite::Visit {
                    tab: "tab-3".into(),
                    url: "https://httpbin.org/html".into(),
                    title: None,
                    visited_at: today_b,
                    same_document: false,
                },
                HistoryWrite::Visit {
                    tab: "tab-1".into(),
                    url: "https://dup.example/a".into(),
                    title: Some("Dup Page".into()),
                    visited_at: yesterday,
                    same_document: false,
                },
            ],
            now,
        )
        .unwrap();
    }
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let proj = rt.create_project(&repo).expect("proj").project.unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt));
    state.update(cx, |s, cx| {
        s.active_project = Some(proj);
        s.right_pane_open = true;
        cx.notify();
    });
    let t1 = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let t2 = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let t3 = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    // URL-less tabs with patched titles: this deterministic GPUI test (no parking) must never
    // launch a real Chromium worker, whose outbox wakes GPUI from the `sage-browser-cdp` thread.
    state.update(cx, |s, cx| {
        for (id, title) in [(t1, "One"), (t2, "Two"), (t3, "Three")] {
            s.apply_browser_tab_patch(
                id,
                BrowserTabMetaPatch {
                    title: Some(title.into()),
                    ..Default::default()
                },
                cx,
            );
        }
    });

    // 1. LL3/P3-11/MM4/P3-10: hovering an inactive tab anchors horizontally near that tab,
    //    Escape does NOT steal focus via PopoverDismissRegistry, and mouse-down dismisses it.
    let win = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), dock, window, cx));
        Root::new(agent, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    draw(&mut vcx);
    assert_eq!(t2, 2);
    let tab1_b = vcx
        .debug_bounds("rp-tab-browser-1")
        .expect("tab1 pill bounds");
    let tab2_b = vcx
        .debug_bounds("rp-tab-browser-2")
        .expect("tab2 pill bounds");
    vcx.simulate_mouse_move(tab2_b.center(), None, Modifiers::none());
    draw(&mut vcx);
    let card_b = vcx
        .debug_bounds("rp-browser-tab-hover-preview")
        .expect("P3-11: hover preview card visible");
    assert!(
        f32::from(card_b.origin.y) >= f32::from(tab2_b.bottom()),
        "P3-11: preview card must open below hovered tab"
    );
    assert!(
        f32::from(card_b.center().x) > f32::from(tab1_b.center().x),
        "P3-11: preview card must shift horizontally toward hovered tab 2"
    );
    let consumed_by_registry =
        vcx.update(|_, cx| sage_gpui::popover::PopoverDismissRegistry::dismiss_all(cx));
    assert!(
        !consumed_by_registry,
        "P3-10: hover preview must not register in PopoverDismissRegistry or swallow Escape"
    );
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("rp-browser-tab-hover-preview").is_some(),
        "P3-10: hover preview stays open across PopoverDismissRegistry::dismiss_all"
    );
    // NN4: clicking outside the right pane (e.g. composer) dismisses the hover preview, AND
    // opening + closing Settings overlay never resurrects the stale hover card.
    vcx.simulate_click(
        gpui::point(gpui::px(80.0), gpui::px(260.0)),
        Modifiers::none(),
    );
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("rp-browser-tab-hover-preview").is_none(),
        "NN4: mouse-down outside right pane (composer) must dismiss tab hover preview"
    );
    vcx.simulate_mouse_move(tab2_b.center(), None, Modifiers::none());
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("rp-browser-tab-hover-preview").is_some(),
        "NN4: fresh hover re-opens tab preview"
    );
    state.update(&mut vcx, |s, cx| {
        s.open_browser_settings(BrowserSettingsTarget::History, cx);
    });
    draw(&mut vcx);
    vcx.simulate_mouse_move(
        gpui::point(gpui::px(80.0), gpui::px(260.0)),
        None,
        Modifiers::none(),
    );
    state.update(&mut vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("rp-browser-tab-hover-preview").is_none(),
        "NN4: closing Settings must not resurrect stale tab preview card"
    );

    // 2. LL7/P2-6/MM5: ⋯ menu omits Print (scope cut) and Import, includes Zoom reset,
    //    and renders rows in ChatGPT order.
    let bp_win = cx.add_window(|window, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), t3, window, cx));
        Root::new(bp, window, cx)
    });
    let mut bp_vcx = VisualTestContext::from_window(bp_win.into(), cx);
    draw(&mut bp_vcx);
    let menu_btn = bp_vcx
        .debug_bounds("browser-menu-trigger")
        .expect("menu trigger");
    bp_vcx.simulate_click(menu_btn.center(), Modifiers::none());
    draw(&mut bp_vcx);
    assert!(
        bp_vcx.debug_bounds("browser-menu-print").is_none(),
        "P2-6: Print row must be removed (no external-browser stand-in)"
    );
    assert!(
        bp_vcx.debug_bounds("browser-menu-import").is_none(),
        "LL7: Import cookies and passwords must be omitted"
    );
    assert!(
        bp_vcx.debug_bounds("browser-zoom-reset").is_some(),
        "MM5: Zoom row must include reset button"
    );
    let ordered = [
        "browser-menu-find",
        "browser-menu-device",
        "browser-menu-screenshot",
        "browser-menu-passwords",
        "browser-menu-downloads",
        "browser-menu-history",
        "browser-menu-clear-data",
    ];
    let mut prev_y = f32::NEG_INFINITY;
    for sel in ordered {
        let y = f32::from(
            bp_vcx
                .debug_bounds(sel)
                .unwrap_or_else(|| panic!("LL7: missing menu row {sel}"))
                .origin
                .y,
        );
        assert!(
            y > prev_y,
            "LL7: menu row {sel} must appear in ChatGPT order"
        );
        prev_y = y;
    }
    let press_enter = |vcx: &mut VisualTestContext| {
        vcx.simulate_keystrokes("enter");
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        draw(vcx);
    };
    bp_vcx.simulate_keystrokes("up up escape");
    draw(&mut bp_vcx);
    assert!(bp_vcx.debug_bounds("browser-menu-find").is_none());
    press_enter(&mut bp_vcx);
    for keys in ["down down down", "down"] {
        bp_vcx.simulate_keystrokes(keys);
        press_enter(&mut bp_vcx);
    }
    bp_vcx.simulate_keystrokes("escape");
    draw(&mut bp_vcx);
    assert!(
        bp_vcx.debug_bounds("browser-menu-find").is_none(),
        "Reset zoom switches itself off and keeps the keyboard"
    );
    press_enter(&mut bp_vcx);
    bp_vcx.simulate_keystrokes("down");
    press_enter(&mut bp_vcx);
    assert!(
        bp_vcx.debug_bounds("browser-find-close").is_some(),
        "the menu opens and runs its first row by keyboard"
    );

    // 3. LL9/MM6/P3-14/P3-15: Settings > Browser > History groups same-day duplicate URL visits
    //    with ×2 badge, local HH:MM time, host+path title for title-less visits, and day headers.
    state.update(&mut bp_vcx, |s, cx| {
        s.open_browser_settings(BrowserSettingsTarget::History, cx);
    });
    let s_win = cx.add_window(|window, cx| {
        let sv = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        Root::new(sv, window, cx)
    });
    let mut s_vcx = VisualTestContext::from_window(s_win.into(), cx);
    draw(&mut s_vcx);
    draw(&mut s_vcx);
    assert!(
        s_vcx.debug_bounds("browser-history-day-Today").is_some(),
        "LL9: History Today section header did not load"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-row-2").is_some(),
        "LL9: latest grouped same-day visit row-2 must render"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-row-1").is_none(),
        "LL9: duplicate same-day visit row-1 must be folded into row-2"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-count-2").is_some(),
        "LL9: ×2 badge must render for grouped same-day visit"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-time-2").is_some(),
        "LL9: HH:MM time column must render"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-row-3").is_some(),
        "MM6: title-less visit row-3 must render"
    );
    assert!(
        s_vcx.debug_bounds("browser-history-row-4").is_some(),
        "LL9: previous-day visit row-4 must render"
    );

    let _ = std::fs::remove_dir_all(&base);
}
