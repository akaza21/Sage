use mermaid_rs_renderer::layout::{DiagramData, Layout};

use super::svg_safe::Rect;
use super::text_extract::around;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitBoxKind {
    Node,
    Note,
    EdgeLabel,
    Subgraph,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn joined(lines: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let lines = lines.into_iter().map(|line| one_line(line.as_ref()));
    let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
    lines.join("\n")
}

pub(super) fn first_line(lines: &[String], fallback: &str) -> String {
    let mut lines = lines.iter().map(|line| one_line(line));
    lines
        .find(|line| !line.is_empty())
        .unwrap_or_else(|| one_line(fallback))
}

pub(super) fn is_drawn((x, y, w, h): Rect) -> bool {
    [x, y, w, h].into_iter().all(f32::is_finite) && w > 0.5 && h > 0.5
}

macro_rules! rect {
    ($part:expr) => {
        ($part.x, $part.y, $part.width, $part.height)
    };
}

pub(super) fn collect_subgraphs(layout: &Layout, cap: usize) -> Vec<(Rect, String)> {
    let mut found = Vec::new();
    let mut add = |rect: Rect, lines: &[String], fallback: &str| {
        found.push((rect, first_line(lines, fallback)));
    };
    for part in &layout.subgraphs {
        add(rect!(part), &part.label_block.lines, &part.label);
    }
    match &layout.diagram {
        DiagramData::Sequence(diagram) => {
            for part in &diagram.boxes {
                if let Some(label) = &part.label {
                    add(rect!(part), &label.lines, "");
                }
            }
            for part in &diagram.frames {
                add(rect!(part), &part.label.text.lines, "");
            }
        }
        DiagramData::C4(diagram) => {
            for part in &diagram.boundaries {
                add(rect!(part), &part.label.lines, &part.label.text);
            }
        }
        DiagramData::Gantt(diagram) => {
            for part in &diagram.sections {
                let rect = (diagram.chart_x, part.y, diagram.chart_width, part.height);
                add(rect, &part.label.lines, "");
            }
        }
        DiagramData::Timeline(diagram) => {
            for part in &diagram.sections {
                add(rect!(part), &part.label.lines, "");
            }
        }
        DiagramData::Journey(diagram) => {
            for part in &diagram.sections {
                add(rect!(part), &part.label.lines, "");
            }
        }
        _ => {}
    }
    found.retain(|(rect, label)| is_drawn(*rect) && !label.is_empty());
    found.truncate(cap);
    found
}

pub(super) fn push_diagram_boxes(
    diagram: &DiagramData,
    add: &mut impl FnMut(Rect, String, HitBoxKind),
) {
    use HitBoxKind::{EdgeLabel, Node, Note};
    match diagram {
        DiagramData::Graph { state_notes } => {
            for note in state_notes {
                add(rect!(note), joined(&note.label.lines), Note);
            }
        }
        DiagramData::Sequence(diagram) => {
            for part in diagram.footboxes.iter().filter(|part| !part.hidden) {
                add(rect!(part), joined(&part.label.lines), Node);
            }
            for note in &diagram.notes {
                add(rect!(note), joined(&note.label.lines), Note);
            }
        }
        DiagramData::C4(diagram) => {
            for shape in &diagram.shapes {
                let mut title = joined(&shape.label.lines);
                if title.is_empty() {
                    title = one_line(&shape.label.text);
                }
                let kind = shape
                    .type_or_techn
                    .as_ref()
                    .map(|kind| one_line(&kind.text));
                let about = shape.descr.as_ref().map(|about| joined(&about.lines));
                let parts = [Some(title), kind, about].into_iter().flatten();
                let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
                add(rect!(shape), parts.join("\n"), Node);
            }
            for link in &diagram.rels {
                let (start, end) = (link.start, link.end);
                let middle = ((start.0 + end.0) * 0.5, (start.1 + end.1) * 0.5);
                let bend = link.waypoints.get(link.waypoints.len() / 2);
                let (x, y) = bend.copied().unwrap_or(middle);
                let (w, h) = (link.label.width.max(36.0), link.label.height.max(18.0));
                let rect = around((x + link.offset_x, y + link.offset_y), w, h);
                add(rect, one_line(&link.label.text), EdgeLabel);
            }
        }
        DiagramData::Gantt(diagram) => {
            for task in &diagram.tasks {
                add(rect!(task), joined(&task.label.lines), Node);
            }
        }
        DiagramData::Timeline(diagram) => {
            for event in &diagram.events {
                let lines = event.events.iter().flat_map(|part| &part.lines);
                add(
                    rect!(event),
                    joined(event.time.lines.iter().chain(lines)),
                    Node,
                );
            }
        }
        DiagramData::Journey(diagram) => {
            for task in &diagram.tasks {
                add(rect!(task), joined(&task.label.lines), Node);
            }
        }
        DiagramData::Sankey(diagram) => {
            for node in &diagram.nodes {
                add(rect!(node), one_line(&node.label), Node);
            }
        }
        DiagramData::Quadrant(diagram) => {
            for at in &diagram.points {
                let (w, h) = (at.label.width.max(24.0), at.label.height.max(18.0));
                add(around((at.x, at.y), w, h), joined(&at.label.lines), Node);
            }
        }
        DiagramData::GitGraph(diagram) => {
            for branch in &diagram.branches {
                let label = &branch.label;
                let rect = (label.bg_x, label.bg_y, label.bg_width, label.bg_height);
                add(rect, one_line(&branch.name), Node);
            }
            for commit in &diagram.commits {
                let label = commit.label.as_ref().map(|label| one_line(&label.text));
                let label = label.filter(|label| !label.is_empty());
                let title = label.unwrap_or_else(|| one_line(&commit.id));
                add(around((commit.x, commit.y), 20.0, 20.0), title, Node);
            }
        }
        _ => {}
    }
}
