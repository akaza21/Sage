//! Diagram-kind-specific hit-box and subgraph extraction from `mermaid_rs_renderer::Layout`
//! for [`super::hit_index::build_hit_index`] (`DIAGRAM-FIT-3`).

use mermaid_rs_renderer::layout::{DiagramData, Layout};

pub(super) type Rect = (f32, f32, f32, f32);
pub(super) const KIND_NODE: u8 = 0;
pub(super) const KIND_NOTE: u8 = 1;
pub(super) const KIND_EDGE: u8 = 2;

pub(super) fn cs(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn cl(ls: &[String]) -> String {
    let v: Vec<_> = ls.iter().map(|s| cs(s)).filter(|s| !s.is_empty()).collect();
    v.join("\n")
}

pub(super) fn lor(ls: &[String], fb: &str) -> String {
    let l = cl(ls);
    if l.is_empty() { cs(fb) } else { l }
}

pub(super) fn ok_r((x, y, w, h): Rect) -> bool {
    [x, y, w, h].into_iter().all(f32::is_finite) && w > 0.5 && h > 0.5
}

fn join_non_empty(mut v: Vec<String>) -> String {
    v.retain(|s| !s.is_empty());
    v.join("\n")
}

pub(super) fn collect_subgraphs(layout: &Layout, cap: usize) -> Vec<(Rect, String)> {
    let mut subs = Vec::new();
    let mut add = |x: f32, y: f32, w: f32, h: f32, raw: String| {
        let label = raw.lines().next().map(cs).unwrap_or_default();
        if ok_r((x, y, w, h)) && !label.is_empty() && subs.len() < cap {
            subs.push(((x, y, w, h), label));
        }
    };
    for s in &layout.subgraphs {
        let l = lor(&s.label_block.lines, &s.label);
        add(s.x, s.y, s.width, s.height, l);
    }
    match &layout.diagram {
        DiagramData::Sequence(s) => {
            for b in &s.boxes {
                if let Some(l) = &b.label {
                    add(b.x, b.y, b.width, b.height, cl(&l.lines));
                }
            }
            for f in &s.frames {
                add(f.x, f.y, f.width, f.height, cl(&f.label.text.lines));
            }
        }
        DiagramData::C4(c4) => {
            for b in &c4.boundaries {
                let l = lor(&b.label.lines, &b.label.text);
                add(b.x, b.y, b.width, b.height, l);
            }
        }
        DiagramData::Gantt(g) => {
            for s in &g.sections {
                add(g.chart_x, s.y, g.chart_width, s.height, cl(&s.label.lines));
            }
        }
        DiagramData::Timeline(t) => {
            for s in &t.sections {
                add(s.x, s.y, s.width, s.height, cl(&s.label.lines));
            }
        }
        DiagramData::Journey(j) => {
            for s in &j.sections {
                add(s.x, s.y, s.width, s.height, cl(&s.label.lines));
            }
        }
        _ => {}
    }
    subs
}

pub(super) fn push_diagram_boxes(d: &DiagramData, f: &mut impl FnMut(Rect, String, u8)) {
    let (node, note, edge) = (KIND_NODE, KIND_NOTE, KIND_EDGE);
    match d {
        DiagramData::Graph { state_notes } => {
            for n in state_notes {
                f((n.x, n.y, n.width, n.height), cl(&n.label.lines), note);
            }
        }
        DiagramData::Sequence(s) => {
            for b in s.footboxes.iter().filter(|n| !n.hidden) {
                f((b.x, b.y, b.width, b.height), cl(&b.label.lines), node);
            }
            for n in &s.notes {
                f((n.x, n.y, n.width, n.height), cl(&n.label.lines), note);
            }
        }
        DiagramData::C4(c4) => {
            for s in &c4.shapes {
                let mut pts = vec![lor(&s.label.lines, &s.label.text)];
                pts.extend(s.type_or_techn.as_ref().map(|t| cs(&t.text)));
                pts.extend(s.descr.as_ref().map(|d| cl(&d.lines)));
                f((s.x, s.y, s.width, s.height), join_non_empty(pts), node);
            }
            for r in &c4.rels {
                let fb = ((r.start.0 + r.end.0) * 0.5, (r.start.1 + r.end.1) * 0.5);
                let m = r
                    .waypoints
                    .get(r.waypoints.len() / 2)
                    .copied()
                    .unwrap_or(fb);
                let (w, h) = (r.label.width.max(36.0), r.label.height.max(18.0));
                let rc = (m.0 + r.offset_x - w * 0.5, m.1 + r.offset_y - h * 0.5, w, h);
                f(rc, cs(&r.label.text), edge);
            }
        }
        DiagramData::Gantt(g) => {
            for t in &g.tasks {
                f((t.x, t.y, t.width, t.height), cl(&t.label.lines), node);
            }
        }
        DiagramData::Timeline(tl) => {
            for ev in &tl.events {
                let mut pts = vec![cl(&ev.time.lines)];
                pts.extend(ev.events.iter().map(|e| cl(&e.lines)));
                f((ev.x, ev.y, ev.width, ev.height), join_non_empty(pts), node);
            }
        }
        DiagramData::Journey(j) => {
            for t in &j.tasks {
                f((t.x, t.y, t.width, t.height), cl(&t.label.lines), node);
            }
        }
        DiagramData::Sankey(sk) => {
            for n in &sk.nodes {
                f((n.x, n.y, n.width, n.height), cs(&n.label), node);
            }
        }
        DiagramData::Quadrant(q) => {
            for p in &q.points {
                let (w, h) = (p.label.width.max(24.0), p.label.height.max(18.0));
                let rc = (p.x - w * 0.5, p.y - h * 0.5, w, h);
                f(rc, cl(&p.label.lines), node);
            }
        }
        DiagramData::GitGraph(gg) => {
            for br in &gg.branches {
                let l = &br.label;
                let rc = (l.bg_x, l.bg_y, l.bg_width, l.bg_height);
                f(rc, cs(&br.name), node);
            }
            for cm in &gg.commits {
                let lbl = cm
                    .label
                    .as_ref()
                    .map(|l| cs(&l.text))
                    .filter(|s| !s.is_empty());
                let rc = (cm.x - 10.0, cm.y - 10.0, 20.0, 20.0);
                f(rc, lbl.unwrap_or_else(|| cs(&cm.id)), node);
            }
        }
        _ => {}
    }
}
