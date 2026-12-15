//! Pure Mermaid & SVG rasterization entry points for inline display and fullscreen Lightbox (`W6`).

use std::sync::Arc;

use gpui::{RenderImage, SvgRenderer};

use super::normalize::LightboxRasterSpec;
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, parse_viewbox_rect, rasterize_svg_for_display,
    rasterize_svg_for_lightbox,
};
use super::{MAX_INPUT_BYTES, render_mermaid, render_mermaid_svg, render_svg_diagram};

/// Computes the intrinsic SVG `(width, height)` of a Mermaid or raw SVG diagram (`T3`/`V7`).
pub(super) fn compute_diagram_natural_size(
    source: &str,
    raw: bool,
    dark: bool,
) -> Option<(f32, f32)> {
    if raw {
        if source.len() > MAX_INPUT_BYTES || find_svg_open_tag(source.trim()).is_none() {
            None
        } else {
            Some(parse_svg_dimensions(source.trim()))
        }
    } else {
        render_mermaid(source, dark)
            .ok()
            .map(|d| (d.width, d.height))
    }
}

fn strip_open_attr(tag: &str, name: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(name) {
        let start = pos + rel;
        let end = start + name.len();
        if start > 0
            && lower.as_bytes()[start - 1].is_ascii_whitespace()
            && let Some(val) = tag[end..]
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
            && let Some(q) = val.bytes().next().filter(|&b| b == b'"' || b == b'\'')
            && let Some(q_end) = val[1..].find(q as char)
        {
            let attr_end = tag.len() - val.len() + 1 + q_end + 1;
            let mut out = String::with_capacity(tag.len());
            out.push_str(&tag[..start - 1]);
            out.push_str(&tag[attr_end..]);
            return out;
        }
        pos = end;
    }
    tag.to_owned()
}

pub(super) fn crop_svg_viewbox(svg: &[u8], crop: (f32, f32, f32, f32)) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(svg).ok()?;
    let (start, end) = find_svg_open_tag(text)?;
    let orig_tag = &text[start..=end];
    let (orig_w, orig_h) = parse_svg_dimensions(orig_tag);
    let (ox, oy, sx, sy) = match parse_viewbox_rect(orig_tag) {
        Some((vx, vy, vw, vh)) => (vx, vy, vw / orig_w.max(1.0), vh / orig_h.max(1.0)),
        None => (0.0, 0.0, 1.0, 1.0),
    };
    let (cx, cy, cw, ch) = crop;
    let vb_x = ox + cx * sx;
    let vb_y = oy + cy * sy;
    let vb_w = (cw * sx).max(1.0);
    let vb_h = (ch * sy).max(1.0);
    let cleaned = strip_open_attr(
        &strip_open_attr(&strip_open_attr(orig_tag, "viewbox"), "width"),
        "height",
    );
    let close_idx = cleaned.len().saturating_sub(1);
    let insert = format!(
        " width=\"{cw:.2}\" height=\"{ch:.2}\" viewBox=\"{vb_x:.2} {vb_y:.2} {vb_w:.2} {vb_h:.2}\""
    );
    let mut out = String::with_capacity(text.len() + insert.len());
    out.push_str(&text[..start]);
    out.push_str(&cleaned[..close_idx]);
    out.push_str(&insert);
    out.push_str(&cleaned[close_idx..]);
    out.push_str(&text[end + 1..]);
    Some(out.into_bytes())
}

/// Display sizing parameters for inline diagram rasterization (`V4`: independent of column width).
#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
    pub scale_factor: f32,
}

#[derive(Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
    pub crop: Option<(f32, f32, f32, f32)>,
}

/// Renders and rasterizes a Mermaid or raw SVG diagram at natural inline display resolution (`D1`).
pub fn rasterize_diagram_for_inline(
    src: &str,
    raw: bool,
    dark: bool,
    spec: DiagramRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size) =
        rasterize_svg_for_display(&d.svg, d.width, d.height, spec.scale_factor, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
        crop: None,
    })
}

/// Re-rasterizes a Mermaid or raw SVG diagram at high resolution for the Lightbox viewport & zoom.
/// Callers must release the returned `RenderImage` via `drop_render_image` when the Lightbox closes.
pub fn rasterize_diagram_for_lightbox_view(
    src: &str,
    raw: bool,
    dark: bool,
    spec: LightboxRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size, crop) =
        rasterize_svg_for_lightbox(&d.svg, d.width, d.height, spec, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
        crop,
    })
}

pub fn rasterize_diagram_for_lightbox(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    rasterize_diagram_for_lightbox_view(
        src,
        raw,
        dark,
        LightboxRasterSpec::default_fit(scale_factor),
        svg,
    )
    .map(|d| d.render_image)
}

/// Tightens `DiagramData::Graph` (flowchart/state/class/ER) canvas bounds around visible nodes,
/// visible subgraphs, routed edges, edge labels, and state notes (`L3`), removing empty vertical
/// and horizontal slack left by hidden anchor nodes or unshrunk layout bounds.
pub(super) fn tighten_graph_layout_bounds(layout: &mut mermaid_rs_renderer::Layout) {
    let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &layout.diagram else {
        return;
    };
    const PAD: f32 = 12.0;
    const LABEL_PAD: f32 = 6.0;
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut include = |x0: f32, y0: f32, x1: f32, y1: f32| {
        if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() {
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
    };
    for node in layout.nodes.values().filter(|n| !n.hidden) {
        include(node.x, node.y, node.x + node.width, node.y + node.height);
    }
    for sub in &layout.subgraphs {
        let invisible = sub.label.trim().is_empty()
            && sub.style.stroke.as_deref() == Some("none")
            && sub.style.fill.as_deref() == Some("none");
        if !invisible {
            include(sub.x, sub.y, sub.x + sub.width, sub.y + sub.height);
        }
    }
    for edge in &layout.edges {
        for &(px, py) in &edge.points {
            include(px, py, px, py);
        }
        for (lbl, anchor) in [
            (&edge.label, edge.label_anchor),
            (&edge.start_label, edge.start_label_anchor),
            (&edge.end_label, edge.end_label_anchor),
        ] {
            if let (Some(tb), Some((ax, ay))) = (lbl, anchor) {
                let hw = tb.width * 0.5 + LABEL_PAD;
                let hh = tb.height * 0.5 + LABEL_PAD;
                include(ax - hw, ay - hh, ax + hw, ay + hh);
            }
        }
    }
    for note in state_notes {
        include(note.x, note.y, note.x + note.width, note.y + note.height);
    }
    if !(min_x.is_finite() && min_y.is_finite() && max_x > min_x && max_y > min_y) {
        return;
    }
    let dx = PAD - min_x;
    let dy = PAD - min_y;
    if dx.abs() > 0.25 || dy.abs() > 0.25 {
        for node in layout.nodes.values_mut() {
            node.x += dx;
            node.y += dy;
        }
        for sub in &mut layout.subgraphs {
            sub.x += dx;
            sub.y += dy;
        }
        for edge in &mut layout.edges {
            for pt in &mut edge.points {
                pt.0 += dx;
                pt.1 += dy;
            }
            for anchor in [
                &mut edge.label_anchor,
                &mut edge.start_label_anchor,
                &mut edge.end_label_anchor,
            ]
            .into_iter()
            .flatten()
            {
                anchor.0 += dx;
                anchor.1 += dy;
            }
        }
        if let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &mut layout.diagram
        {
            for note in state_notes {
                note.x += dx;
                note.y += dy;
            }
        }
    }
    layout.width = (max_x - min_x + PAD * 2.0).max(1.0);
    layout.height = (max_y - min_y + PAD * 2.0).max(1.0);
}
