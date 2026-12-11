//! Pure-Rust Mermaid-to-SVG engine and GPU-native GPUI diagram cards.

mod card;
mod flowchart;
mod graph_svg;
mod sequence;

use std::fmt;

use crate::theme::SagePalette;

pub use card::{has_mermaid_blocks, render_markdown_with_mermaid, render_mermaid_card};

pub const MAX_INPUT_BYTES: usize = 32 * 1024;
pub const MAX_NODES: usize = 80;
pub const MAX_EDGES: usize = 120;
pub const MAX_PARTICIPANTS: usize = 16;
pub const MAX_MESSAGES: usize = 60;
pub const MAX_LABEL_CHARS: usize = 80;
pub const MAX_DIAGRAMS_PER_MESSAGE: usize = 8;

/// Color tokens for generated Mermaid SVGs, derived from `SagePalette`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MermaidTheme {
    pub bg: &'static str,
    pub node_fill: &'static str,
    pub node_stroke: &'static str,
    pub text: &'static str,
    pub muted: &'static str,
    pub accent: &'static str,
    pub edge: &'static str,
}

impl MermaidTheme {
    pub const fn dark() -> Self {
        Self {
            bg: "#201F1E",
            node_fill: "#262624",
            node_stroke: "#3D3C39",
            text: "#EEEDE6",
            muted: "#8F8E87",
            accent: "#4C9DF3",
            edge: "#8F8E87",
        }
    }

    pub const fn light() -> Self {
        Self {
            bg: "#FFFFFF",
            node_fill: "#F7F7F9",
            node_stroke: "#D4D6DD",
            text: "#111114",
            muted: "#5C606A",
            accent: "#2563EB",
            edge: "#5C606A",
        }
    }

    pub const fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    pub fn from_palette(palette: &SagePalette) -> Self {
        Self::for_dark(palette.is_dark)
    }
}

/// Rendered SVG payload and intrinsic canvas dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedDiagram {
    pub svg: Vec<u8>,
    pub width: f32,
    pub height: f32,
    pub kind: &'static str,
}

/// Typed errors produced by the pure-Rust Mermaid renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MermaidError {
    InputTooLarge,
    Empty,
    Unsupported(String),
    LimitExceeded(&'static str),
    Parse(String),
}

impl fmt::Display for MermaidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => write!(
                f,
                "Mermaid diagram exceeds the {} KiB input limit.",
                MAX_INPUT_BYTES / 1024
            ),
            Self::Empty => write!(f, "Mermaid diagram is empty."),
            Self::Unsupported(kind) => write!(
                f,
                "Unsupported Mermaid diagram type '{kind}' (supported: flowchart, graph, sequenceDiagram, stateDiagram)."
            ),
            Self::LimitExceeded(what) => {
                write!(f, "Mermaid diagram exceeds the maximum {what} cap.")
            }
            Self::Parse(msg) => write!(f, "Mermaid parse error: {msg}"),
        }
    }
}

impl std::error::Error for MermaidError {}

/// Segment of an assistant Markdown document split around fenced `mermaid` blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment {
    Prose(String),
    Mermaid(String),
}

/// Escapes all XML special characters so user labels can never inject SVG markup.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn clamp_label(input: &str) -> String {
    let cleaned: String = input
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= MAX_LABEL_CHARS {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(MAX_LABEL_CHARS - 1).collect();
    out.push('…');
    out
}

fn svg_arrow_head(x1: f32, y1: f32, x2: f32, y2: f32, color: &str) -> String {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let (ux, uy) = (dx / len, dy / len);
    let (bx, by) = (x2 - ux * 8.0, y2 - uy * 8.0);
    let (lx, ly) = (bx - uy * 4.2, by + ux * 4.2);
    let (rx, ry) = (bx + uy * 4.2, by - ux * 4.2);
    format!(
        "<polygon points=\"{x2:.1},{y2:.1} {lx:.1},{ly:.1} {rx:.1},{ry:.1}\" fill=\"{color}\"/>"
    )
}

/// Parses and renders a Mermaid diagram to UTF-8 SVG bytes.
pub fn render_mermaid(source: &str, dark: bool) -> Result<RenderedDiagram, MermaidError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(MermaidError::InputTooLarge);
    }
    let header = source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("%%"))
        .ok_or(MermaidError::Empty)?;
    let first_tok = header.split_whitespace().next().unwrap_or("");
    let theme = MermaidTheme::for_dark(dark);
    match first_tok {
        "flowchart" | "graph" => flowchart::render_flowchart(source, theme),
        "sequenceDiagram" => sequence::render_sequence(source, theme),
        "stateDiagram" | "stateDiagram-v2" => flowchart::render_state_diagram(source, theme),
        other => Err(MermaidError::Unsupported(other.to_owned())),
    }
}

/// Convenience entrypoint returning a displayable error string for UI callers.
pub fn render_mermaid_svg(source: &str, dark: bool) -> Result<RenderedDiagram, String> {
    render_mermaid(source, dark).map_err(|e| e.to_string())
}

/// Splits Markdown around fenced ```` ```mermaid ```` blocks (capped at 8 diagrams per message).
pub fn split_mermaid_blocks(markdown: &str) -> Vec<MarkdownSegment> {
    let mut segments = Vec::new();
    let mut prose = String::new();
    let mut outer_fence: Option<(char, usize)> = None;
    let mut in_mermaid: Option<(usize, String, String)> = None;
    let mut diagrams = 0usize;

    for raw_line in markdown.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        if let Some((fence_len, open_line, mut buf)) = in_mermaid.take() {
            if is_closing_fence(trimmed, '`', fence_len) {
                if !prose.trim().is_empty() {
                    segments.push(MarkdownSegment::Prose(std::mem::take(&mut prose)));
                } else {
                    prose.clear();
                }
                segments.push(MarkdownSegment::Mermaid(buf));
                diagrams += 1;
            } else {
                buf.push_str(raw_line);
                in_mermaid = Some((fence_len, open_line, buf));
            }
            continue;
        }
        if let Some((fch, flen)) = outer_fence {
            prose.push_str(raw_line);
            if is_closing_fence(trimmed, fch, flen) {
                outer_fence = None;
            }
            continue;
        }
        if let Some((fch, flen, info)) = parse_opening_fence(trimmed) {
            let lang = info.split_whitespace().next().unwrap_or("");
            if fch == '`'
                && lang.eq_ignore_ascii_case("mermaid")
                && diagrams < MAX_DIAGRAMS_PER_MESSAGE
            {
                in_mermaid = Some((flen, raw_line.to_owned(), String::new()));
                continue;
            }
            outer_fence = Some((fch, flen));
        }
        prose.push_str(raw_line);
    }
    if let Some((_, open_line, buf)) = in_mermaid {
        prose.push_str(&open_line);
        prose.push_str(&buf);
    }
    if !prose.trim().is_empty() || (segments.is_empty() && !prose.is_empty()) {
        segments.push(MarkdownSegment::Prose(prose));
    }
    segments
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim();
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count, rest))
}

fn is_closing_fence(trimmed: &str, ch: char, min_len: usize) -> bool {
    trimmed.len() >= min_len && trimmed.chars().all(|c| c == ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_supported_diagrams_and_escapes_xml() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "flowchart TD\nA[Start] --> B{Check}\nB -->|Yes| C((Done))\nB -.-> D(Retry)",
                "Flowchart",
                "Start",
                "Done",
            ),
            (
                "graph LR\nAuth[Auth Service] ==> API[Gateway]\nAPI -- call --> DB((SQLite))",
                "Flowchart",
                "Auth Service",
                "SQLite",
            ),
            (
                "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nU->>S: Login\nS-->>U: 200 OK",
                "Sequence",
                "User",
                "200 OK",
            ),
            (
                "stateDiagram-v2\n[*] --> Idle\nIdle --> Running : start\nRunning --> [*]",
                "State",
                "Idle",
                "Running",
            ),
            (
                "flowchart TD\nA[\"<script>alert('x')</script>\"] --> B[1 & 2 < 3]",
                "Flowchart",
                "&lt;script&gt;",
                "1 &amp; 2 &lt; 3",
            ),
        ];
        for &(src, kind, a, b) in cases {
            for dark in [true, false] {
                let d = render_mermaid_svg(src, dark).expect("diagram should render");
                assert_eq!(d.kind, kind);
                assert!(d.width > 0.0 && d.height > 0.0);
                let svg = String::from_utf8(d.svg).expect("utf-8");
                assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
                assert!(svg.contains(a) && svg.contains(b) && !svg.contains("<script>"));
            }
        }
    }

    #[test]
    fn enforces_bounds_and_splits_markdown_safely() {
        let big = format!("flowchart TD\n{}", "A --> B\n".repeat(5000));
        assert!(matches!(
            render_mermaid(&big, true),
            Err(MermaidError::InputTooLarge)
        ));
        assert!(matches!(
            render_mermaid("  \n%% only\n", true),
            Err(MermaidError::Empty)
        ));
        assert!(matches!(
            render_mermaid("pie\n\"A\":1", false),
            Err(MermaidError::Unsupported(_))
        ));
        let nodes: String = (0..=MAX_NODES).map(|i| format!("N{i}[n]\n")).collect();
        assert!(matches!(
            render_mermaid(&format!("flowchart TD\n{nodes}"), true),
            Err(MermaidError::LimitExceeded(_))
        ));

        let md = "Intro\n```mermaid\nflowchart TD\nA --> B\n```\nOutro\n";
        assert_eq!(
            split_mermaid_blocks(md),
            vec![
                MarkdownSegment::Prose("Intro\n".into()),
                MarkdownSegment::Mermaid("flowchart TD\nA --> B\n".into()),
                MarkdownSegment::Prose("Outro\n".into()),
            ]
        );
        assert!(!has_mermaid_blocks(&split_mermaid_blocks(
            "```mermaid\nA --> B"
        )));
        assert!(!has_mermaid_blocks(&split_mermaid_blocks(
            "````md\n```mermaid\nA --> B\n```\n````\n"
        )));
        let ten = "```mermaid\nflowchart TD\nA --> B\n```\n".repeat(10);
        let n = split_mermaid_blocks(&ten)
            .iter()
            .filter(|s| matches!(s, MarkdownSegment::Mermaid(_)))
            .count();
        assert_eq!(n, MAX_DIAGRAMS_PER_MESSAGE);
    }
}
