//! Pure-Rust parser for Mermaid `flowchart`, `graph`, `stateDiagram`, and `stateDiagram-v2`.

use std::collections::HashMap;

use super::graph_svg::emit_graph_svg;
use super::{MAX_EDGES, MAX_NODES, MermaidError, MermaidTheme, RenderedDiagram, clamp_label};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    TopDown,
    LeftRight,
    RightLeft,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeShape {
    Rect,
    Rounded,
    Diamond,
    Circle,
    Start,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

pub(super) struct Node {
    pub(super) label: String,
    pub(super) shape: NodeShape,
}

pub(super) struct Edge {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) label: Option<String>,
    pub(super) style: EdgeStyle,
}

pub(super) struct Graph {
    pub(super) dir: Direction,
    pub(super) nodes: Vec<Node>,
    pub(super) edges: Vec<Edge>,
    index: HashMap<String, usize>,
}

impl Graph {
    fn new(dir: Direction) -> Self {
        Self {
            dir,
            nodes: Vec::new(),
            edges: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn upsert(
        &mut self,
        id: &str,
        label: Option<String>,
        shape: Option<NodeShape>,
        default_shape: NodeShape,
    ) -> Result<usize, MermaidError> {
        if let Some(&idx) = self.index.get(id) {
            if let Some(lbl) = label {
                self.nodes[idx].label = lbl;
            }
            if let Some(sh) = shape {
                self.nodes[idx].shape = sh;
            }
            return Ok(idx);
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(MermaidError::LimitExceeded("nodes"));
        }
        let idx = self.nodes.len();
        self.nodes.push(Node {
            label: label.unwrap_or_else(|| clamp_label(id)),
            shape: shape.unwrap_or(default_shape),
        });
        self.index.insert(id.to_owned(), idx);
        Ok(idx)
    }

    fn add_edge(
        &mut self,
        from: usize,
        to: usize,
        label: Option<String>,
        style: EdgeStyle,
    ) -> Result<(), MermaidError> {
        if self.edges.len() >= MAX_EDGES {
            return Err(MermaidError::LimitExceeded("edges"));
        }
        self.edges.push(Edge {
            from,
            to,
            label,
            style,
        });
        Ok(())
    }
}

fn active_lines(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
}

pub(super) fn render_flowchart(
    source: &str,
    theme: MermaidTheme,
) -> Result<RenderedDiagram, MermaidError> {
    let mut lines = active_lines(source);
    let header = lines.next().ok_or(MermaidError::Empty)?;
    let dir = parse_direction(header.split_whitespace().nth(1).unwrap_or("TD"));
    let mut graph = Graph::new(dir);

    for raw_line in lines {
        for stmt in if raw_line.contains('"') {
            vec![raw_line]
        } else {
            raw_line.split(';').collect()
        } {
            let line = stmt.trim().trim_end_matches(';').trim();
            if line.is_empty() || is_ignored_flowchart_line(line) {
                continue;
            }
            parse_flowchart_stmt(line, &mut graph)?;
        }
    }
    emit_graph_svg(&graph, theme, "Flowchart")
}

pub(super) fn render_state_diagram(
    source: &str,
    theme: MermaidTheme,
) -> Result<RenderedDiagram, MermaidError> {
    let mut lines = active_lines(source);
    let _header = lines.next().ok_or(MermaidError::Empty)?;
    let mut graph = Graph::new(Direction::TopDown);

    for line in lines {
        if let Some(dir_str) = line.strip_prefix("direction ") {
            graph.dir = parse_direction(dir_str.trim());
        } else if line.starts_with("note ") || matches!(line, "end note" | "{" | "}") {
            continue;
        } else if let Some((lhs, rhs_all)) = line.split_once("-->") {
            let (rhs, label) = match rhs_all.split_once(':') {
                Some((r, lbl)) => (r.trim(), Some(clamp_label(lbl)).filter(|s| !s.is_empty())),
                None => (rhs_all.trim(), None),
            };
            let from = upsert_state_endpoint(&mut graph, lhs.trim(), true)?;
            let to = upsert_state_endpoint(&mut graph, rhs, false)?;
            graph.add_edge(from, to, label, EdgeStyle::Solid)?;
        } else if let Some(rest) = line.strip_prefix("state ")
            && let Some((raw_lbl, raw_id)) = rest.split_once(" as ")
        {
            let lbl = clamp_label(raw_lbl.trim().trim_matches('"'));
            let id = raw_id.trim();
            if !id.is_empty() {
                graph.upsert(id, Some(lbl), Some(NodeShape::Rounded), NodeShape::Rounded)?;
            }
        } else if let Some((id, desc)) = line.split_once(':') {
            let id = id.trim();
            let desc = clamp_label(desc);
            if !id.is_empty() && !desc.is_empty() {
                graph.upsert(id, Some(desc), Some(NodeShape::Rounded), NodeShape::Rounded)?;
            }
        }
    }
    emit_graph_svg(&graph, theme, "State")
}

fn upsert_state_endpoint(g: &mut Graph, raw: &str, src: bool) -> Result<usize, MermaidError> {
    if raw == "[*]" {
        let (id, sh) = if src {
            ("__start__", NodeShape::Start)
        } else {
            ("__end__", NodeShape::End)
        };
        return g.upsert(id, Some(String::new()), Some(sh), sh);
    }
    let id = raw.trim_end_matches(';').trim();
    if id.is_empty() {
        return Err(MermaidError::Parse("empty state endpoint".into()));
    }
    g.upsert(id, None, None, NodeShape::Rounded)
}

fn parse_direction(tok: &str) -> Direction {
    match tok.to_ascii_uppercase().as_str() {
        "LR" => Direction::LeftRight,
        "RL" => Direction::RightLeft,
        _ => Direction::TopDown,
    }
}

fn is_ignored_flowchart_line(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    matches!(
        first.to_ascii_lowercase().as_str(),
        "subgraph" | "end" | "classdef" | "class" | "style" | "linkstyle" | "click" | "direction"
    )
}

fn parse_flowchart_stmt(mut rest: &str, graph: &mut Graph) -> Result<(), MermaidError> {
    let mut prev: Option<usize> = None;
    let mut pending: Option<(EdgeStyle, Option<String>)> = None;
    let mut no_close = [false; 3];

    while let Some((start, end, style, label)) = find_next_edge(rest, &mut no_close) {
        let node_idx = register_node_token(rest[..start].trim(), graph)?;
        if let (Some(from), Some((st, lbl))) = (prev, pending.take())
            && let Some(to) = node_idx
        {
            graph.add_edge(from, to, lbl, st)?;
        }
        if node_idx.is_some() {
            prev = node_idx;
        }
        pending = Some((style, label));
        rest = rest[end..].trim();
    }
    let last_idx = register_node_token(rest, graph)?;
    if let (Some(from), Some((st, lbl)), Some(to)) = (prev, pending, last_idx) {
        graph.add_edge(from, to, lbl, st)?;
    }
    Ok(())
}

fn register_node_token(raw: &str, graph: &mut Graph) -> Result<Option<usize>, MermaidError> {
    let trimmed = raw.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let split_at = trimmed
        .find(['[', '(', '{', ' ', '\t'])
        .unwrap_or(trimmed.len());
    let id = &trimmed[..split_at];
    if id.is_empty() {
        return Ok(None);
    }
    let rest = trimmed[split_at..].trim();
    let (label, shape) = if rest.is_empty() {
        (None, None)
    } else if let Some(s) = strip_pair(rest, "((", "))") {
        (Some(clean_label(s)), Some(NodeShape::Circle))
    } else if let Some(s) = strip_pair(rest, "([", "])").or_else(|| strip_pair(rest, "(", ")")) {
        (Some(clean_label(s)), Some(NodeShape::Rounded))
    } else if let Some(s) = strip_pair(rest, "{{", "}}").or_else(|| strip_pair(rest, "{", "}")) {
        (Some(clean_label(s)), Some(NodeShape::Diamond))
    } else if let Some(s) = strip_pair(rest, "[[", "]]").or_else(|| strip_pair(rest, "[", "]")) {
        (Some(clean_label(s)), Some(NodeShape::Rect))
    } else {
        (None, None)
    };
    graph.upsert(id, label, shape, NodeShape::Rect).map(Some)
}

fn strip_pair<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    s.strip_prefix(open)?.strip_suffix(close)
}

fn clean_label(raw: &str) -> String {
    let t = raw.trim();
    let unq = t
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(t);
    clamp_label(unq)
}

fn find_next_edge(
    s: &str,
    no_close: &mut [bool; 3],
) -> Option<(usize, usize, EdgeStyle, Option<String>)> {
    let mut depth = 0i32;
    let mut in_quotes = false;
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '[' | '(' | '{' if !in_quotes => depth += 1,
            ']' | ')' | '}' if !in_quotes => depth = (depth - 1).max(0),
            _ => {}
        }
        if !in_quotes
            && depth == 0
            && let Some((op_len, style, inline_lbl)) = match_edge_op(&s[i..], no_close)
        {
            let (pipe_len, pipe_lbl) = parse_pipe_label(&s[i + op_len..]);
            return Some((i, i + op_len + pipe_len, style, inline_lbl.or(pipe_lbl)));
        }
    }
    None
}

fn match_edge_op(
    tail: &str,
    no_close: &mut [bool; 3],
) -> Option<(usize, EdgeStyle, Option<String>)> {
    const LABELED: &[(&str, &str, EdgeStyle)] = &[
        ("-. ", " .->", EdgeStyle::Dashed),
        ("== ", " ==>", EdgeStyle::Thick),
        ("-- ", " -->", EdgeStyle::Solid),
    ];
    for (idx, &(open, close, style)) in LABELED.iter().enumerate() {
        if no_close[idx] {
            continue;
        }
        if let Some(rest) = tail.strip_prefix(open) {
            if let Some(end) = rest.find(close) {
                let lbl = clamp_label(&rest[..end]);
                let len = open.len() + end + close.len();
                return Some((len, style, (!lbl.is_empty()).then_some(lbl)));
            }
            no_close[idx] = true;
        }
    }
    const PLAIN: &[(&str, EdgeStyle)] = &[
        ("-.->", EdgeStyle::Dashed),
        ("==>", EdgeStyle::Thick),
        ("-->", EdgeStyle::Solid),
        ("---", EdgeStyle::Solid),
    ];
    PLAIN
        .iter()
        .find(|&&(op, _)| tail.starts_with(op))
        .map(|&(op, style)| (op.len(), style, None))
}

fn parse_pipe_label(after: &str) -> (usize, Option<String>) {
    let trimmed_start = after.trim_start();
    let ws = after.len() - trimmed_start.len();
    if let Some(rest) = trimmed_start.strip_prefix('|')
        && let Some(end) = rest.find('|')
    {
        let lbl = clamp_label(&rest[..end]);
        return (ws + 1 + end + 1, (!lbl.is_empty()).then_some(lbl));
    }
    (0, None)
}
