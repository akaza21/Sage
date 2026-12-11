//! Layered BFS layout and SVG emitter shared by Mermaid flowcharts and state diagrams.

use std::collections::VecDeque;
use std::fmt::Write as _;

use super::flowchart::{Direction, Edge, EdgeStyle, Graph, Node, NodeShape};
use super::{MermaidError, MermaidTheme, RenderedDiagram, escape_xml, svg_arrow_head};

#[derive(Clone, Copy)]
struct BoxPos {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
}

pub(super) fn emit_graph_svg(
    graph: &Graph,
    theme: MermaidTheme,
    kind: &'static str,
) -> Result<RenderedDiagram, MermaidError> {
    if graph.nodes.is_empty() {
        return Err(MermaidError::Parse("diagram contains no nodes".into()));
    }
    let (pos, width, height) = layout_graph(graph);
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.1}\" height=\"{height:.1}\" viewBox=\"0 0 {width:.1} {height:.1}\">"
    );
    let _ = write!(
        svg,
        "<rect width=\"{width:.1}\" height=\"{height:.1}\" rx=\"8\" fill=\"{}\"/>",
        theme.bg
    );
    for edge in &graph.edges {
        emit_edge(
            &mut svg,
            edge,
            pos[edge.from],
            pos[edge.to],
            graph.dir,
            theme,
        );
    }
    for (node, &b) in graph.nodes.iter().zip(&pos) {
        emit_node(&mut svg, node, b, theme);
    }
    svg.push_str("</svg>");
    Ok(RenderedDiagram {
        svg: svg.into_bytes(),
        width,
        height,
        kind,
    })
}

fn layout_graph(graph: &Graph) -> (Vec<BoxPos>, f32, f32) {
    let n = graph.nodes.len();
    let mut adj = vec![Vec::new(); n];
    let mut in_deg = vec![0usize; n];
    for e in &graph.edges {
        adj[e.from].push(e.to);
        if e.from != e.to {
            in_deg[e.to] += 1;
        }
    }
    let mut layer = vec![0usize; n];
    let mut seen = vec![false; n];
    let mut queue = VecDeque::new();
    for (i, &deg) in in_deg.iter().enumerate() {
        if deg == 0 {
            seen[i] = true;
            queue.push_back(i);
        }
    }
    for start in 0..n {
        if queue.is_empty() && !seen[start] {
            seen[start] = true;
            queue.push_back(start);
        }
        while let Some(u) = queue.pop_front() {
            for &v in &adj[u] {
                if !seen[v] {
                    seen[v] = true;
                    layer[v] = layer[u] + 1;
                    queue.push_back(v);
                }
            }
        }
    }
    let max_layer = layer.iter().copied().max().unwrap_or(0);
    let mut buckets = vec![Vec::new(); max_layer + 1];
    for (idx, &l) in layer.iter().enumerate() {
        buckets[l].push(idx);
    }
    let sizes: Vec<(f32, f32)> = graph.nodes.iter().map(node_size).collect();
    let mut pos = vec![
        BoxPos {
            cx: 0.0,
            cy: 0.0,
            w: 0.0,
            h: 0.0,
        };
        n
    ];
    let (pad, rank_gap, cross_gap) = (24.0_f32, 62.0_f32, 26.0_f32);

    if graph.dir == Direction::TopDown {
        let row_ws: Vec<f32> = buckets
            .iter()
            .map(|b| {
                b.iter().map(|&i| sizes[i].0).sum::<f32>()
                    + cross_gap * b.len().saturating_sub(1) as f32
            })
            .collect();
        let total_w = row_ws.iter().copied().fold(220.0_f32, f32::max) + pad * 2.0;
        let mut y = pad;
        for (b, row_w) in buckets.iter().zip(row_ws) {
            let row_h = b.iter().map(|&i| sizes[i].1).fold(0.0_f32, f32::max);
            let mut x = (total_w - row_w) * 0.5;
            for &i in b {
                let (w, h) = sizes[i];
                pos[i] = BoxPos {
                    cx: x + w * 0.5,
                    cy: y + row_h * 0.5,
                    w,
                    h,
                };
                x += w + cross_gap;
            }
            y += row_h + rank_gap;
        }
        let total_h = (y - rank_gap + pad).max(120.0);
        return (pos, total_w, total_h);
    }

    let col_hs: Vec<f32> = buckets
        .iter()
        .map(|b| {
            b.iter().map(|&i| sizes[i].1).sum::<f32>()
                + cross_gap * b.len().saturating_sub(1) as f32
        })
        .collect();
    let total_h = col_hs.iter().copied().fold(140.0_f32, f32::max) + pad * 2.0;
    let mut x = pad;
    for (b, col_h) in buckets.iter().zip(col_hs) {
        let col_w = b.iter().map(|&i| sizes[i].0).fold(0.0_f32, f32::max);
        let mut y = (total_h - col_h) * 0.5;
        for &i in b {
            let (w, h) = sizes[i];
            pos[i] = BoxPos {
                cx: x + col_w * 0.5,
                cy: y + h * 0.5,
                w,
                h,
            };
            y += h + cross_gap;
        }
        x += col_w + rank_gap;
    }
    let total_w = (x - rank_gap + pad).max(220.0);
    if graph.dir == Direction::RightLeft {
        for p in &mut pos {
            p.cx = total_w - p.cx;
        }
    }
    (pos, total_w, total_h)
}

fn node_size(node: &Node) -> (f32, f32) {
    let text_w = node.label.chars().count() as f32 * 7.2;
    match node.shape {
        NodeShape::Start | NodeShape::End => (24.0, 24.0),
        NodeShape::Circle => {
            let d = (text_w + 26.0).clamp(54.0, 124.0);
            (d, d)
        }
        NodeShape::Diamond => {
            let w = (text_w + 42.0).clamp(96.0, 210.0);
            (w, (w * 0.5).clamp(50.0, 86.0))
        }
        NodeShape::Rect | NodeShape::Rounded => ((text_w + 32.0).clamp(96.0, 240.0), 40.0),
    }
}

fn emit_edge(
    svg: &mut String,
    edge: &Edge,
    a: BoxPos,
    b: BoxPos,
    dir: Direction,
    theme: MermaidTheme,
) {
    let (x1, y1, x2, y2, cx, cy) = if edge.from == edge.to {
        let rx = a.cx + a.w * 0.5;
        (rx, a.cy - 8.0, rx, a.cy + 8.0, rx + 36.0, a.cy)
    } else {
        match dir {
            Direction::TopDown if b.cy > a.cy + 1.0 => {
                let (x1, y1, x2, y2) = (a.cx, a.cy + a.h * 0.5, b.cx, b.cy - b.h * 0.5);
                (x1, y1, x2, y2, (x1 + x2) * 0.5, (y1 + y2) * 0.5)
            }
            Direction::TopDown => {
                let (x1, y1, x2, y2) = (a.cx + a.w * 0.5, a.cy, b.cx + b.w * 0.5, b.cy);
                (x1, y1, x2, y2, x1.max(x2) + 34.0, (y1 + y2) * 0.5)
            }
            Direction::LeftRight if b.cx > a.cx + 1.0 => {
                let (x1, y1, x2, y2) = (a.cx + a.w * 0.5, a.cy, b.cx - b.w * 0.5, b.cy);
                (x1, y1, x2, y2, (x1 + x2) * 0.5, (y1 + y2) * 0.5)
            }
            Direction::RightLeft if b.cx + 1.0 < a.cx => {
                let (x1, y1, x2, y2) = (a.cx - a.w * 0.5, a.cy, b.cx + b.w * 0.5, b.cy);
                (x1, y1, x2, y2, (x1 + x2) * 0.5, (y1 + y2) * 0.5)
            }
            _ => {
                let (x1, y1, x2, y2) = (a.cx, a.cy - a.h * 0.5, b.cx, b.cy - b.h * 0.5);
                (x1, y1, x2, y2, (x1 + x2) * 0.5, y1.min(y2) - 34.0)
            }
        }
    };
    let (sw, dash) = match edge.style {
        EdgeStyle::Solid => ("1.5", ""),
        EdgeStyle::Dashed => ("1.5", " stroke-dasharray=\"5,4\""),
        EdgeStyle::Thick => ("2.6", ""),
    };
    let _ = write!(
        svg,
        "<path d=\"M {x1:.1} {y1:.1} Q {cx:.1} {cy:.1} {x2:.1} {y2:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{sw}\"{dash}/>",
        theme.edge
    );
    svg.push_str(&svg_arrow_head(cx, cy, x2, y2, theme.edge));
    if let Some(lbl) = &edge.label {
        let mx = 0.25 * x1 + 0.5 * cx + 0.25 * x2;
        let my = 0.25 * y1 + 0.5 * cy + 0.25 * y2;
        let pw = (lbl.chars().count() as f32 * 6.5 + 12.0).max(28.0);
        let _ = write!(
            svg,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{pw:.1}\" height=\"18\" rx=\"4\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1\"/>",
            mx - pw * 0.5,
            my - 9.0,
            theme.bg,
            theme.node_stroke
        );
        let _ = write!(
            svg,
            "<text x=\"{mx:.1}\" y=\"{my:.1}\" text-anchor=\"middle\" dominant-baseline=\"central\" fill=\"{}\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
            theme.muted,
            escape_xml(lbl)
        );
    }
}

fn emit_node(svg: &mut String, node: &Node, b: BoxPos, theme: MermaidTheme) {
    let (x, y) = (b.cx - b.w * 0.5, b.cy - b.h * 0.5);
    match node.shape {
        NodeShape::Rect => {
            let _ = write!(
                svg,
                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"6\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1.5\"/>",
                b.w, b.h, theme.node_fill, theme.node_stroke
            );
        }
        NodeShape::Rounded => {
            let _ = write!(
                svg,
                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"18\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1.5\"/>",
                b.w, b.h, theme.node_fill, theme.node_stroke
            );
        }
        NodeShape::Diamond => {
            let _ = write!(
                svg,
                "<polygon points=\"{:.1},{y:.1} {:.1},{:.1} {:.1},{:.1} {x:.1},{:.1}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1.5\"/>",
                b.cx,
                b.cx + b.w * 0.5,
                b.cy,
                b.cx,
                y + b.h,
                b.cy,
                theme.node_fill,
                theme.accent
            );
        }
        NodeShape::Circle => {
            let _ = write!(
                svg,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.1}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1.5\"/>",
                b.cx,
                b.cy,
                b.w * 0.5,
                theme.node_fill,
                theme.accent
            );
        }
        NodeShape::Start => {
            let _ = write!(
                svg,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"9\" fill=\"{}\"/>",
                b.cx, b.cy, theme.accent
            );
            return;
        }
        NodeShape::End => {
            let _ = write!(
                svg,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"11\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\"/><circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"6\" fill=\"{}\"/>",
                b.cx, b.cy, theme.accent, b.cx, b.cy, theme.accent
            );
            return;
        }
    }
    let _ = write!(
        svg,
        "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" dominant-baseline=\"central\" fill=\"{}\" font-family=\"sans-serif\" font-size=\"12.5\">{}</text>",
        b.cx,
        b.cy,
        theme.text,
        escape_xml(&node.label)
    );
}
