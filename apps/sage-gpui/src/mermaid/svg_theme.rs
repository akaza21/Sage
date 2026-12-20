//! Mermaid SVG theme tokens (respecting active dark preset and user accent),
//! root-level edge-label hoisting above nodes, and CSS injection.

use gpui::{Hsla, hsla};

use crate::theme::{ACCENT_SWATCHES, SagePalette, active_dark_preset, format_rgb_hex};

pub const DIAGRAM_CANVAS_BG: &str = "transparent";
pub const BOLD_SMALL_TEXT_SCALE_THRESHOLD: f32 = 0.75;

/// Diagram SVG hex colors derived directly from `SagePalette` theme tokens and active accent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramThemeHex {
    pub node_fill: String,
    pub node_border: String,
    pub text: String,
    pub edge: String,
    pub edge_label_bg: String,
    pub secondary: String,
    pub cluster: String,
    pub accent: String,
    pub pie: [String; 12],
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let r = (rgb.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    format_rgb_hex((r << 16) | (g << 8) | b)
}

fn swatch_hex(idx: usize, dark: bool, fallback: Hsla) -> String {
    ACCENT_SWATCHES
        .get(idx)
        .map(|s| if dark { s.dark_hex } else { s.light_hex }.to_owned())
        .unwrap_or_else(|| hsla_to_hex(fallback))
}

fn distinct_pie_palette(p: &SagePalette, dark: bool) -> [String; 12] {
    let accent = hsla_to_hex(p.accent);
    let (sat, lit) = if dark { (0.62, 0.62) } else { (0.65, 0.44) };
    let candidates = [
        swatch_hex(0, dark, p.accent),                   // indigo
        swatch_hex(2, dark, p.success),                  // emerald
        swatch_hex(4, dark, p.warning),                  // amber
        swatch_hex(5, dark, p.danger),                   // rose
        swatch_hex(3, dark, p.brand_antigravity),        // violet
        swatch_hex(1, dark, p.accent_text),              // blue
        hsla_to_hex(hsla(192.0 / 360.0, sat, lit, 1.0)), // cyan
        hsla_to_hex(hsla(24.0 / 360.0, sat, lit, 1.0)),  // orange
        hsla_to_hex(hsla(155.0 / 360.0, sat, lit, 1.0)), // teal
        hsla_to_hex(hsla(318.0 / 360.0, sat, lit, 1.0)), // magenta
        hsla_to_hex(hsla(84.0 / 360.0, sat, lit, 1.0)),  // lime
        hsla_to_hex(hsla(210.0 / 360.0, sat, lit, 1.0)), // sky
        hsla_to_hex(hsla(350.0 / 360.0, sat, lit, 1.0)), // coral
    ];
    let mut picked: Vec<String> = Vec::with_capacity(12);
    picked.push(accent);
    for c in candidates {
        if picked.len() == 12 {
            break;
        }
        if !picked
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&c))
        {
            picked.push(c);
        }
    }
    std::array::from_fn(|i| picked[i].clone())
}

/// Derives quiet, high-contrast Mermaid diagram colors from `SagePalette` tokens and the user's
/// active accent color (falling back to the default preset accent when unset).
pub fn diagram_theme_hex(dark: bool) -> DiagramThemeHex {
    let p = SagePalette::for_theme_and_preset(
        if dark {
            sage_workbench_store::UiTheme::Dark
        } else {
            sage_workbench_store::UiTheme::Light
        },
        active_dark_preset(),
    );
    DiagramThemeHex {
        node_fill: hsla_to_hex(p.subcard),
        node_border: hsla_to_hex(p.hairline_strong),
        text: hsla_to_hex(p.text_primary),
        edge: hsla_to_hex(p.text_secondary),
        edge_label_bg: hsla_to_hex(p.card),
        secondary: hsla_to_hex(p.row_selected),
        cluster: hsla_to_hex(p.input_bg),
        accent: hsla_to_hex(p.accent),
        pie: distinct_pie_palette(&p, dark),
    }
}

fn merge_svg_class(elem: &str, extra_class: &str) -> String {
    if let Some(pos) = elem.find("class=\"") {
        let insert_at = pos + "class=\"".len();
        let mut out = String::with_capacity(elem.len() + extra_class.len() + 1);
        out.push_str(&elem[..insert_at]);
        out.push_str(extra_class);
        out.push(' ');
        out.push_str(&elem[insert_at..]);
        out
    } else {
        elem.replacen("<rect ", &format!("<rect class=\"{extra_class}\" "), 1)
    }
}

fn strip_svg_attr(tag: &str, attr: &str) -> String {
    let pat = format!(" {attr}=\"");
    let Some(start) = tag.find(&pat) else {
        return tag.to_owned();
    };
    let val_start = start + pat.len();
    let Some(end_rel) = tag[val_start..].find('"') else {
        return tag.to_owned();
    };
    let mut out = String::with_capacity(tag.len());
    out.push_str(&tag[..start]);
    out.push_str(&tag[val_start + end_rel + 1..]);
    out
}

fn upgrade_label_rect(elem: &str) -> String {
    let no_stroke = strip_svg_attr(
        &strip_svg_attr(&strip_svg_attr(elem, "stroke"), "stroke-opacity"),
        "stroke-width",
    );
    let no_fill_op = strip_svg_attr(&no_stroke, "fill-opacity");
    merge_svg_class(&no_fill_op, "edgeLabelBg").replacen(
        "/>",
        " fill-opacity=\"0.98\" stroke=\"none\"/>",
        1,
    )
}

fn is_rounded_node_or_actor_rect(elem: &str, node_theme: Option<(&str, &str)>) -> bool {
    let Some((node_fill, node_border)) = node_theme else {
        return false;
    };
    elem.contains("rx=\"3\"")
        && elem.contains("ry=\"3\"")
        && !elem.contains("class=")
        && elem.contains(&format!("fill=\"{node_fill}\""))
        && elem.contains(&format!("stroke=\"{node_border}\""))
}

fn style_node_rect_radius(elem: &str) -> String {
    let mut out = elem.replacen("rx=\"3\"", "rx=\"8\"", 1);
    out = out.replacen("ry=\"3\"", "ry=\"8\"", 1);
    out
}

fn insert_text_font_weight_tag(tag: &str, weight: &str, out: &mut String) -> bool {
    if tag.contains("font-weight=") {
        out.push_str(tag);
        return false;
    }
    let gt = tag.len().saturating_sub(1);
    let insert_at = if tag.ends_with("/>") {
        gt.saturating_sub(1)
    } else {
        gt
    };
    out.push_str(&tag[..insert_at]);
    out.push_str(" font-weight=\"");
    out.push_str(weight);
    out.push('"');
    out.push_str(&tag[insert_at..]);
    true
}

fn ensure_text_font_weight(slice: &str, weight: &str) -> (String, bool) {
    if !slice.contains("<text ") {
        return (slice.to_owned(), false);
    }
    let mut out = String::with_capacity(slice.len() + 64);
    let mut rest = slice;
    let mut changed = false;
    while let Some(pos) = rest.find("<text ") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(gt) = after.find('>') else {
            out.push_str(after);
            return (out, changed);
        };
        changed |= insert_text_font_weight_tag(&after[..=gt], weight, &mut out);
        rest = &after[gt + 1..];
    }
    out.push_str(rest);
    (out, changed)
}

/// Moves root-level edge-label background pills (`<rect ... data-label-kind=...>`) and
/// `<g class="edgeLabel">` groups to the end of the root `<svg>` so edge labels always paint on
/// top of both edges and nodes with a unified borderless page-background knock-out (`D1`).
/// Labels inside a `<g transform=...>` are upgraded in place and preserved even when no root label
/// is hoisted.
fn hoist_edge_labels_with_node_theme(
    svg: &str,
    node_theme: Option<(&str, &str)>,
    weight: &str,
) -> String {
    let Some(close_svg) = svg.rfind("</svg>") else {
        return svg.to_owned();
    };
    let head = &svg[..close_svg];
    let tail = &svg[close_svg..];
    let mut kept = String::with_capacity(svg.len());
    let mut hoisted = String::new();
    let mut modified = false;
    let mut group_has_transform: Vec<bool> = Vec::new();
    let mut transform_depth = 0usize;
    let mut i = 0usize;
    let bytes = head.as_bytes();
    while i < bytes.len() {
        if head[i..].starts_with("<g")
            && bytes
                .get(i + 2)
                .is_some_and(|b| matches!(b, b' ' | b'>' | b'/'))
        {
            if transform_depth == 0
                && head[i..].starts_with("<g class=\"edgeLabel\"")
                && let Some(close_rel) = find_matching_group_close(&head[i..])
            {
                let (styled_grp, grp_changed) =
                    ensure_text_font_weight(&head[i..i + close_rel], weight);
                hoisted.push_str(&styled_grp);
                modified |= grp_changed;
                i += close_rel;
                continue;
            }
            if let Some(gt_rel) = head[i..].find('>') {
                let tag = &head[i..i + gt_rel + 1];
                let self_closing = tag.ends_with("/>");
                if !self_closing {
                    let has_tf = tag.contains("transform=");
                    group_has_transform.push(has_tf);
                    if has_tf {
                        transform_depth += 1;
                    }
                }
                kept.push_str(tag);
                i += gt_rel + 1;
                continue;
            }
        } else if head[i..].starts_with("</g>") {
            if group_has_transform.pop() == Some(true) {
                transform_depth = transform_depth.saturating_sub(1);
            }
            kept.push_str("</g>");
            i += 4;
            continue;
        }
        if head[i..].starts_with("<rect ")
            && let Some(end_rel) = head[i..].find("/>")
        {
            let elem = &head[i..i + end_rel + 2];
            if elem.contains("data-label-kind=") {
                let upgraded = upgrade_label_rect(elem);
                modified = true;
                if transform_depth == 0 {
                    hoisted.push_str(&upgraded);
                } else {
                    kept.push_str(&upgraded);
                }
                i += end_rel + 2;
                continue;
            }
            if is_rounded_node_or_actor_rect(elem, node_theme) {
                kept.push_str(&style_node_rect_radius(elem));
                modified = true;
                i += end_rel + 2;
                continue;
            }
        }
        if head[i..].starts_with("<text ")
            && let Some(gt_rel) = head[i..].find('>')
        {
            modified |= insert_text_font_weight_tag(&head[i..=i + gt_rel], weight, &mut kept);
            i += gt_rel + 1;
            continue;
        }
        let ch = head[i..].chars().next().unwrap_or('\0');
        kept.push(ch);
        i += ch.len_utf8();
    }
    if !modified && hoisted.is_empty() {
        return svg.to_owned();
    }
    kept.push_str(&hoisted);
    kept.push_str(tail);
    kept
}

fn find_matching_group_close(slice: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < slice.len() {
        if slice[i..].starts_with("<g")
            && slice
                .as_bytes()
                .get(i + 2)
                .is_some_and(|b| matches!(b, b' ' | b'>' | b'/'))
        {
            depth += 1;
            i += 2;
        } else if slice[i..].starts_with("</g>") {
            depth = depth.saturating_sub(1);
            i += 4;
            if depth == 0 {
                return Some(i);
            }
        } else {
            let ch = slice[i..].chars().next()?;
            i += ch.len_utf8();
        }
    }
    None
}

fn svg_attr_f32(tag: &str, name: &str) -> Option<f32> {
    let pat = format!("{name}=\"");
    let start = tag.find(&pat)? + pat.len();
    let end = tag[start..].find('"')? + start;
    tag[start..end].trim().parse::<f32>().ok()
}

fn replace_mermaid_image_tags(svg: &str, fg_hex: &str) -> String {
    if !svg.contains("<image") {
        return svg.to_owned();
    }
    let mut out = String::with_capacity(svg.len() + 128);
    let mut rest = svg;
    while let Some(pos) = rest.find("<image") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let (tag, next) = if let Some(end) = after.find("/>") {
            (&after[..end + 2], &after[end + 2..])
        } else if let Some(end) = after.find("</image>") {
            (
                &after[..end + "</image>".len()],
                &after[end + "</image>".len()..],
            )
        } else {
            break;
        };
        if let (Some(x), Some(y), Some(w), Some(h)) = (
            svg_attr_f32(tag, "x"),
            svg_attr_f32(tag, "y"),
            svg_attr_f32(tag, "width"),
            svg_attr_f32(tag, "height"),
        ) && w > 4.0
            && h > 4.0
        {
            let cx = x + w * 0.5;
            let head_r = (w.min(h) * 0.22).max(2.5);
            let head_cy = y + h * 0.30;
            let sh_top = y + h * 0.56;
            let sh_bot = y + h * 0.92;
            let sh_w = w * 0.38;
            out.push_str(&format!(
                "<g class=\"c4-person-icon\"><circle cx=\"{cx:.1}\" cy=\"{head_cy:.1}\" r=\"{head_r:.1}\" fill=\"{fg_hex}\"/><path d=\"M{:.1},{sh_bot:.1} C{:.1},{sh_top:.1} {:.1},{sh_top:.1} {:.1},{sh_bot:.1} Z\" fill=\"{fg_hex}\"/></g>",
                cx - sh_w,
                cx - sh_w,
                cx + sh_w,
                cx + sh_w,
            ));
        }
        rest = next;
    }
    out.push_str(rest);
    out
}

/// Injects high-contrast theme-aware CSS rules into rendered Mermaid SVGs (strictly compliant
/// with `svg_safe::validate_diagram_svg` — no `opacity` or layer properties), replaces C4
/// `<image>` tags with safe inline vector person icons (`P3-3`), and hoists edge labels above
/// nodes so labels never get clipped beneath adjacent node boxes.
pub fn inject_mermaid_theme_css(svg: &str, dark: bool) -> String {
    inject_mermaid_theme_css_with_weight(svg, dark, false)
}

/// Variant of [`inject_mermaid_theme_css`] selecting Semibold (`600`, resolving to native
/// `Segoe UI Semibold` on Windows) when `bold_small_text` is enabled (`shown_scale < 0.75`).
pub fn inject_mermaid_theme_css_with_weight(
    svg: &str,
    dark: bool,
    bold_small_text: bool,
) -> String {
    let t = diagram_theme_hex(dark);
    let weight = if bold_small_text { "600" } else { "500" };
    let css = format!(
        "<style>.node rect{{fill:{};stroke:{};}}marker path,marker polygon{{fill:{};stroke:{};}}.edgeLabel text{{fill:{};font-weight:{weight};}}.edgeLabel rect,.edgeLabelBg{{fill:{};stroke:none;stroke-width:0;}}</style>",
        t.node_fill, t.node_border, t.edge, t.edge, t.text, t.edge_label_bg,
    );
    let Some(gt) = svg.find('>') else {
        return svg.to_owned();
    };
    let mut out = String::with_capacity(svg.len() + css.len());
    out.push_str(&svg[..=gt]);
    out.push_str(&css);
    out.push_str(&svg[gt + 1..]);
    let cleaned = replace_mermaid_image_tags(&out, &t.text);
    hoist_edge_labels_with_node_theme(&cleaned, Some((&t.node_fill, &t.node_border)), weight)
}

/// Switches injected Mermaid text weight between `500` and `600` without re-running Mermaid layout.
pub(super) fn apply_mermaid_text_weight(svg: &[u8], bold_small_text: bool) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(svg) else {
        return svg.to_vec();
    };
    let (from_a, to_a, from_c, to_c) = if bold_small_text {
        (
            "font-weight=\"500\"",
            "font-weight=\"600\"",
            "font-weight:500;",
            "font-weight:600;",
        )
    } else {
        (
            "font-weight=\"600\"",
            "font-weight=\"500\"",
            "font-weight:600;",
            "font-weight:500;",
        )
    };
    if !text.contains(from_a) && !text.contains(from_c) {
        return svg.to_vec();
    }
    text.replace(from_a, to_a)
        .replace(from_c, to_c)
        .into_bytes()
}
