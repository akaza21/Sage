//! Mermaid source normalization (edge-label quote stripping), high-contrast theme SVG styling,
//! and readable minimum display-scale math for wide flowcharts (`S-21`).

use mermaid_rs_renderer::Graph;

use super::zoom_pan::{MAX_ZOOM, MIN_ZOOM};

/// Minimum legible initial/fit scale for diagrams (at 14px font -> ~10.1px minimum text).
pub const MIN_READABLE_DIAGRAM_SCALE: f32 = 0.72;

pub const DARK_NODE_FILL: &str = "#18181B";
pub const DARK_NODE_BORDER: &str = "#3F3F46";
pub const DARK_TEXT_COLOR: &str = "#F4F4F5";
pub const DARK_EDGE_COLOR: &str = "#A1A1AA";
pub const DARK_CANVAS_BG: &str = "#111114";

pub const LIGHT_NODE_FILL: &str = "#FFFFFF";
pub const LIGHT_NODE_BORDER: &str = "#D4D4D8";
pub const LIGHT_TEXT_COLOR: &str = "#18181B";
pub const LIGHT_EDGE_COLOR: &str = "#52525B";
pub const LIGHT_CANVAS_BG: &str = "#FFFFFF";

/// Computed display sizing for a diagram inside a `DiagramCanvas` viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramDisplayLayout {
    pub base_width: f32,
    pub base_height: f32,
    pub display_width: f32,
    pub display_height: f32,
    pub effective_scale: f32,
    pub overflows_viewport: bool,
}

/// Computes readable diagram display dimensions:
/// - In Fit / initial view, clamps scale to at least `MIN_READABLE_DIAGRAM_SCALE` so wide
///   flowcharts never shrink into unreadable 4px micro-text and instead pan/scroll cleanly.
/// - At `100%` (non-fit zoom), uses true 1:1 intrinsic dimensions scaled by `zoom`.
pub fn compute_diagram_display_layout(
    intrinsic_w: f32,
    intrinsic_h: f32,
    avail_w: f32,
    avail_h: f32,
    fit_mode: bool,
    zoom: f32,
) -> DiagramDisplayLayout {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let (aw, ah) = (avail_w.max(160.0), avail_h.max(96.0));
    let raw_fit = (aw / w).min(ah / h).min(1.0);
    if fit_mode {
        let effective_scale = raw_fit.clamp(MIN_READABLE_DIAGRAM_SCALE, 1.0);
        let display_width = (w * effective_scale).max(1.0);
        let display_height = (h * effective_scale).max(1.0);
        let overflows_viewport = display_width > aw + 1.0 || display_height > ah + 1.0;
        DiagramDisplayLayout {
            base_width: display_width,
            base_height: display_height,
            display_width,
            display_height,
            effective_scale,
            overflows_viewport,
        }
    } else {
        let effective_scale = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let display_width = (w * effective_scale).max(1.0);
        let display_height = (h * effective_scale).max(1.0);
        let overflows_viewport = display_width > aw + 1.0 || display_height > ah + 1.0;
        DiagramDisplayLayout {
            base_width: w,
            base_height: h,
            display_width,
            display_height,
            effective_scale,
            overflows_viewport,
        }
    }
}

/// Strips outer matching literal quotes (`"..."` / `'...'`) and stray unmatched leading/trailing
/// quotes from a Mermaid edge label while preserving genuine inner text.
pub fn strip_edge_label_quotes(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        if let Some(inner) = s
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| {
                s.strip_prefix('\'')
                    .and_then(|rest| rest.strip_suffix('\''))
            })
        {
            s = inner.trim();
            continue;
        }
        break;
    }
    if s.matches('"').count() == 1 {
        if let Some(rest) = s.strip_prefix('"') {
            s = rest.trim();
        } else if let Some(rest) = s.strip_suffix('"') {
            s = rest.trim();
        }
    }
    s.to_owned()
}

/// Normalizes flowchart edge-label quoting before `mermaid-rs-renderer` parses the diagram so
/// `-->|"text"|`, `--> |"text"|`, and `-->|text"|` render without literal quote glyphs or
/// malformed edge splits.
pub fn normalize_mermaid_source(source: &str, is_flowchart: bool) -> String {
    if !is_flowchart {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    for (idx, line) in source.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let clean_line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = clean_line.trim_start();
        if trimmed.starts_with("%%") || trimmed.starts_with("click ") {
            out.push_str(clean_line);
        } else {
            out.push_str(&normalize_flowchart_line(clean_line));
        }
        if line.ends_with('\r') {
            out.push('\r');
        }
    }
    out
}

fn normalize_flowchart_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut bracket_depth: usize = 0;
    let mut in_bracket_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if bracket_depth > 0 {
            if let Some(q) = in_bracket_quote {
                if b == q {
                    in_bracket_quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                in_bracket_quote = Some(b);
            } else if matches!(b, b'[' | b'(' | b'{') {
                bracket_depth += 1;
            } else if matches!(b, b']' | b')' | b'}') {
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if matches!(b, b'[' | b'(' | b'{') {
            bracket_depth = 1;
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'|'
            && prev_non_ws_is_arrow(&out)
            && let Some(end_rel) = line[i + 1..].find('|')
        {
            let inner = &line[i + 1..i + 1 + end_rel];
            let cleaned = strip_edge_label_quotes(inner);
            // Remove stray spaces between arrow token and opening `|` so PIPE_LABEL_RE matches.
            while out.ends_with([' ', '\t']) {
                out.pop();
            }
            out.push('|');
            out.push_str(&cleaned);
            out.push('|');
            i = i + 1 + end_rel + 1;
            continue;
        }

        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn prev_non_ws_is_arrow(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let last = *bytes.last().unwrap_or(&0);
    if !matches!(last, b'>' | b'-' | b'=' | b'.' | b'o' | b'x') {
        return false;
    }
    let tail_start = trimmed
        .rfind(|c: char| c.is_ascii_whitespace() || matches!(c, ']' | ')' | '}' | ';'))
        .map_or(0, |idx| idx + 1);
    let tail = &trimmed[tail_start..];
    tail.contains("--") || tail.contains("==") || tail.contains("..") || tail.contains("->")
}

/// Cleans any residual literal quotes from parsed graph edge labels before layout computation.
pub(super) fn normalize_parsed_graph(graph: &mut Graph) {
    for edge in &mut graph.edges {
        clean_opt_label(&mut edge.label);
        clean_opt_label(&mut edge.start_label);
        clean_opt_label(&mut edge.end_label);
    }
}

fn clean_opt_label(slot: &mut Option<String>) {
    if let Some(raw) = slot.as_deref() {
        let cleaned = strip_edge_label_quotes(raw);
        if cleaned.is_empty() {
            *slot = None;
        } else {
            *slot = Some(cleaned);
        }
    }
}

/// Injects high-contrast theme-aware CSS rules into rendered Mermaid SVGs (strictly compliant
/// with `svg_safe::validate_diagram_svg` — no `opacity` or layer properties).
pub fn inject_mermaid_theme_css(svg: &str, dark: bool) -> String {
    let css = if dark {
        format!(
            "<style>.node rect,.node polygon,.node circle,.node ellipse{{fill:{DARK_NODE_FILL};stroke:{DARK_NODE_BORDER};stroke-width:1.4px;}}.node text{{fill:{DARK_TEXT_COLOR};}}.edgePath{{stroke:{DARK_EDGE_COLOR};}}.edgeLabel text{{fill:{DARK_EDGE_COLOR};}}.edgeLabel rect{{fill:{DARK_NODE_FILL};stroke:{DARK_NODE_BORDER};}}</style>"
        )
    } else {
        format!(
            "<style>.node rect,.node polygon,.node circle,.node ellipse{{fill:{LIGHT_NODE_FILL};stroke:{LIGHT_NODE_BORDER};stroke-width:1.4px;}}.node text{{fill:{LIGHT_TEXT_COLOR};}}.edgePath{{stroke:{LIGHT_EDGE_COLOR};}}.edgeLabel text{{fill:{LIGHT_EDGE_COLOR};}}.edgeLabel rect{{fill:{LIGHT_NODE_FILL};stroke:{LIGHT_NODE_BORDER};}}</style>"
        )
    };
    let Some(gt) = svg.find('>') else {
        return svg.to_owned();
    };
    let mut out = String::with_capacity(svg.len() + css.len());
    out.push_str(&svg[..=gt]);
    out.push_str(&css);
    out.push_str(&svg[gt + 1..]);
    out
}
