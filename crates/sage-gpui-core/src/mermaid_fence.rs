//! Pure Mermaid/SVG markdown fence scanner, diagram header classifier, and artifact token
//! header constant (zero `mermaid-rs-renderer` or GPUI dependency).

pub const MAX_DIAGRAMS_PER_MESSAGE: usize = 8;
pub const ARTIFACT_TOKEN_HEADER: &str = "X-Sage-Artifact-Token";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment {
    Prose(String),
    Drawing(String),
    Mermaid(String),
    Svg(String),
}

pub fn first_header_line(raw: &str) -> Option<&str> {
    let mut in_front_matter = false;
    raw.lines().find_map(|line| {
        if line.trim() == "---" {
            in_front_matter = !in_front_matter;
            return None;
        }
        let body = line.split("%%").next()?.trim();
        (!in_front_matter && !body.is_empty()).then_some(body)
    })
}

pub fn detect_mermaid_kind(raw: &str) -> Option<&'static str> {
    let header = first_header_line(raw)?;
    if header.contains("+---") || header.contains(['┌', '┐', '└', '┘', '│', '─', '┼', '┬', '┴'])
    {
        return None;
    }
    let lower = header.to_ascii_lowercase();
    let name = lower.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
    Some(match name {
        "flowchart" | "graph" => {
            let rest = lower[name.len()..].trim_start();
            let direction = rest.split_whitespace().next().unwrap_or("td");
            let direction = direction.trim_end_matches(';');
            if !matches!(direction, "td" | "tb" | "lr" | "rl" | "bt") {
                return None;
            }
            "Flowchart"
        }
        "sequencediagram" => "Sequence",
        "classdiagram" => "Class",
        "statediagram" => "State",
        "erdiagram" => "ER",
        "gantt" => "Gantt",
        "pie" => "Pie",
        "gitgraph" => "GitGraph",
        "mindmap" => "Mindmap",
        "timeline" => "Timeline",
        "journey" => "Journey",
        "xychart" => "XYChart",
        "quadrantchart" => "Quadrant",
        "sankey" => "Sankey",
        "architecture" => "Architecture",
        "block" => "Block",
        "c4" | "c4context" | "c4container" | "c4component" | "c4dynamic" | "c4deployment" => "C4",
        "kanban" => "Kanban",
        "packet" => "Packet",
        "radar" => "Radar",
        "treemap" => "Treemap",
        "requirementdiagram" | "zenuml" => "Mermaid",
        _ => return None,
    })
}

pub fn is_supported_mermaid_header(raw: &str) -> bool {
    detect_mermaid_kind(raw).is_some()
}

fn is_drawn_line(line: &str) -> bool {
    let line = line.trim();
    let framed = |edge: char| line.len() > 2 && line.starts_with(edge) && line.ends_with(edge);
    framed('|')
        || (framed('+') && line.contains("--"))
        || line.chars().any(|c| ('\u{2500}'..='\u{259f}').contains(&c))
}

pub fn is_text_drawing(code: &str) -> bool {
    let drawn = code.lines().filter(|line| is_drawn_line(line)).count();
    drawn > 1 || drawn == 1 && code.lines().count() == 1
}

pub fn needs_segments(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| !matches!(s, MarkdownSegment::Prose(_)))
}

pub fn svg_tag_starts(lower: &str) -> impl Iterator<Item = usize> {
    lower.match_indices("<svg").filter_map(|(at, tag)| {
        let next = lower.as_bytes().get(at + tag.len());
        next.is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            .then_some(at)
    })
}

struct Fence {
    mark: char,
    len: usize,
    text: String,
    body_at: usize,
    diagram: Option<fn(String) -> MarkdownSegment>,
}

impl Fence {
    fn open(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let info = trimmed.trim_start_matches(mark);
        let len = trimmed.len() - info.len();
        if len < 3 || (mark == '`' && info.contains('`')) {
            return None;
        }
        let language = info.split_whitespace().next().unwrap_or("");
        let is = |name| mark == '`' && language.eq_ignore_ascii_case(name);
        Some(Self {
            mark,
            len,
            text: line.to_owned(),
            body_at: line.len(),
            diagram: if is("mermaid") {
                Some(MarkdownSegment::Mermaid)
            } else if is("svg") {
                Some(MarkdownSegment::Svg)
            } else {
                None
            },
        })
    }

    fn closes_with(&self, line: &str) -> bool {
        let line = line.trim();
        line.len() >= self.len && line.chars().all(|c| c == self.mark)
    }
}

pub fn split_mermaid_blocks(markdown: &str) -> Vec<MarkdownSegment> {
    let (mut segments, mut prose, mut diagrams) = (Vec::new(), String::new(), 0);
    let mut open: Option<Fence> = None;
    for line in markdown.split_inclusive('\n') {
        if let Some(mut fence) = open.take() {
            let body_end = fence.text.len();
            fence.text.push_str(line);
            if !fence.closes_with(line) {
                open = Some(fence);
            } else if let Some(diagram) = fence.diagram {
                push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
                segments.push(diagram(fence.text[fence.body_at..body_end].to_owned()));
                diagrams += 1;
            } else if fence.text.starts_with(fence.mark) && is_text_drawing(&fence.text) {
                segments.push(MarkdownSegment::Drawing(fence.text));
            } else {
                push_or_merge_prose(&mut segments, fence.text);
            }
            continue;
        }
        let Some(mut fence) = Fence::open(line) else {
            prose.push_str(line);
            continue;
        };
        if diagrams >= MAX_DIAGRAMS_PER_MESSAGE {
            fence.diagram = None;
        }
        if fence.diagram.is_none() {
            push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
        }
        open = Some(fence);
    }
    let is_blank = !prose.is_empty() && prose.trim().is_empty();
    push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
    if is_blank && segments.is_empty() {
        segments.push(MarkdownSegment::Prose(prose));
    }
    if let Some(fence) = open {
        push_or_merge_prose(&mut segments, fence.text);
    }
    segments
}

fn push_or_merge_prose(segments: &mut Vec<MarkdownSegment>, text: String) {
    if let Some(MarkdownSegment::Prose(before)) = segments.last_mut() {
        before.push_str(&text);
    } else {
        segments.push(MarkdownSegment::Prose(text));
    }
}

fn push_prose_with_raw_svgs(
    prose: &mut String,
    segments: &mut Vec<MarkdownSegment>,
    diagrams: &mut usize,
) {
    let text = std::mem::take(prose);
    let push_prose = |segments: &mut Vec<MarkdownSegment>, text: &str| {
        if !text.trim().is_empty() || matches!(segments.last(), Some(MarkdownSegment::Prose(_))) {
            push_or_merge_prose(segments, text.to_owned());
        }
    };
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    for start in svg_tag_starts(&lower) {
        let is_quoted = lower[..start].ends_with('`');
        let is_whole = lower[start..].len() > "<svg".len();
        if start < at || is_quoted || !is_whole {
            continue;
        }
        let close = lower[start..].find("</svg>");
        let Some(close) = close.filter(|_| *diagrams < MAX_DIAGRAMS_PER_MESSAGE) else {
            break;
        };
        push_prose(segments, &text[at..start]);
        at = start + close + "</svg>".len();
        segments.push(MarkdownSegment::Svg(text[start..at].to_owned()));
        *diagrams += 1;
    }
    push_prose(segments, &text[at..]);
}
