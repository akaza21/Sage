//! Pure-Rust parser and SVG emitter for Mermaid `sequenceDiagram`.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::{
    MAX_MESSAGES, MAX_PARTICIPANTS, MermaidError, MermaidTheme, RenderedDiagram, clamp_label,
    escape_xml, svg_arrow_head,
};

struct Participant {
    label: String,
    is_actor: bool,
}

struct Message {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
}

const ARROWS: &[(&str, bool)] = &[
    ("-->>", true),
    ("-->", true),
    ("--x", true),
    ("--)", true),
    ("->>", false),
    ("->", false),
    ("-x", false),
    ("-)", false),
];

pub(super) fn render_sequence(
    source: &str,
    theme: MermaidTheme,
) -> Result<RenderedDiagram, MermaidError> {
    let mut participants: Vec<Participant> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<Message> = Vec::new();

    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"));
    let _header = lines.next().ok_or(MermaidError::Empty)?;

    for line in lines {
        let line = line.trim_end_matches(';').trim();
        if line.is_empty() || is_ignored_seq_line(line) {
            continue;
        }
        if let Some(rest) = line.strip_prefix("participant ") {
            upsert_decl(&mut participants, &mut index, rest, false)?;
            continue;
        }
        if let Some(rest) = line.strip_prefix("actor ") {
            upsert_decl(&mut participants, &mut index, rest, true)?;
            continue;
        }
        if let Some((lhs, rhs_all, dashed)) = split_seq_arrow(line) {
            let (rhs, label) = match rhs_all.split_once(':') {
                Some((r, lbl)) => (r.trim(), clamp_label(lbl)),
                None => (rhs_all.trim(), String::new()),
            };
            let from_id = lhs.trim();
            let to_id = rhs.trim_start_matches(['+', '-']).trim();
            if from_id.is_empty() || to_id.is_empty() {
                continue;
            }
            let from = upsert_participant(&mut participants, &mut index, from_id, None, false)?;
            let to = upsert_participant(&mut participants, &mut index, to_id, None, false)?;
            if messages.len() >= MAX_MESSAGES {
                return Err(MermaidError::LimitExceeded("sequence messages"));
            }
            messages.push(Message {
                from,
                to,
                label,
                dashed,
            });
        }
    }

    if participants.is_empty() {
        return Err(MermaidError::Parse(
            "sequenceDiagram has no participants".into(),
        ));
    }
    Ok(emit_sequence_svg(&participants, &messages, theme))
}

fn is_ignored_seq_line(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    matches!(
        first.to_ascii_lowercase().as_str(),
        "autonumber"
            | "activate"
            | "deactivate"
            | "note"
            | "loop"
            | "alt"
            | "else"
            | "opt"
            | "par"
            | "and"
            | "critical"
            | "rect"
            | "end"
            | "title"
    )
}

fn upsert_decl(
    participants: &mut Vec<Participant>,
    index: &mut HashMap<String, usize>,
    rest: &str,
    is_actor: bool,
) -> Result<(), MermaidError> {
    let (id, label) = match rest.split_once(" as ") {
        Some((id, lbl)) => (id.trim(), Some(clamp_label(lbl))),
        None => (rest.trim(), None),
    };
    if id.is_empty() {
        return Ok(());
    }
    upsert_participant(participants, index, id, label, is_actor)?;
    Ok(())
}

fn upsert_participant(
    participants: &mut Vec<Participant>,
    index: &mut HashMap<String, usize>,
    id: &str,
    label: Option<String>,
    is_actor: bool,
) -> Result<usize, MermaidError> {
    if let Some(&idx) = index.get(id) {
        if let Some(lbl) = label {
            participants[idx].label = lbl;
        }
        if is_actor {
            participants[idx].is_actor = true;
        }
        return Ok(idx);
    }
    if participants.len() >= MAX_PARTICIPANTS {
        return Err(MermaidError::LimitExceeded("sequence participants"));
    }
    let idx = participants.len();
    participants.push(Participant {
        label: label.unwrap_or_else(|| clamp_label(id)),
        is_actor,
    });
    index.insert(id.to_owned(), idx);
    Ok(idx)
}

fn split_seq_arrow(line: &str) -> Option<(&str, &str, bool)> {
    let mut best: Option<(usize, usize, bool)> = None;
    for &(op, dashed) in ARROWS {
        if let Some(pos) = line.find(op) {
            let better = match best {
                None => true,
                Some((bpos, blen, _)) => pos < bpos || (pos == bpos && op.len() > blen),
            };
            if better {
                best = Some((pos, op.len(), dashed));
            }
        }
    }
    let (pos, len, dashed) = best?;
    Some((&line[..pos], &line[pos + len..], dashed))
}

fn emit_sequence_svg(
    participants: &[Participant],
    messages: &[Message],
    theme: MermaidTheme,
) -> RenderedDiagram {
    let (pad, box_h, col_gap, row_h) = (24.0_f32, 34.0_f32, 34.0_f32, 44.0_f32);
    let widths: Vec<f32> = participants
        .iter()
        .map(|p| (p.label.chars().count() as f32 * 7.4 + 28.0).clamp(92.0, 176.0))
        .collect();
    let mut cx = Vec::with_capacity(participants.len());
    let mut cursor_x = pad;
    for &w in &widths {
        cx.push(cursor_x + w * 0.5);
        cursor_x += w + col_gap;
    }
    let has_self = messages.iter().any(|m| m.from == m.to);
    let extra_right = if has_self { 46.0 } else { 0.0 };
    let width = (cursor_x - col_gap + pad + extra_right).max(240.0);
    let top_y = pad;
    let body_top = top_y + box_h + 26.0;
    let msg_span = messages.len().max(1) as f32 * row_h;
    let bot_y = body_top + msg_span + 10.0;
    let height = bot_y + box_h + pad;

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

    for &x in &cx {
        let _ = write!(
            svg,
            "<line x1=\"{x:.1}\" y1=\"{:.1}\" x2=\"{x:.1}\" y2=\"{bot_y:.1}\" stroke=\"{}\" stroke-width=\"1.2\" stroke-dasharray=\"4,4\"/>",
            top_y + box_h,
            theme.muted
        );
    }

    for (i, msg) in messages.iter().enumerate() {
        let y = body_top + i as f32 * row_h + 12.0;
        let dash = if msg.dashed {
            " stroke-dasharray=\"5,4\""
        } else {
            ""
        };
        if msg.from == msg.to {
            let x = cx[msg.from];
            let loop_x = x + 38.0;
            let _ = write!(
                svg,
                "<path d=\"M {x:.1} {y:.1} L {loop_x:.1} {y:.1} L {loop_x:.1} {:.1} L {x:.1} {:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"1.5\"{dash}/>",
                y + 18.0,
                y + 18.0,
                theme.edge
            );
            svg.push_str(&svg_arrow_head(loop_x, y + 18.0, x, y + 18.0, theme.edge));
            if !msg.label.is_empty() {
                emit_seq_label(&mut svg, loop_x + 4.0, y - 8.0, &msg.label, theme, "start");
            }
        } else {
            let x1 = cx[msg.from];
            let x2 = cx[msg.to];
            let _ = write!(
                svg,
                "<line x1=\"{x1:.1}\" y1=\"{y:.1}\" x2=\"{x2:.1}\" y2=\"{y:.1}\" stroke=\"{}\" stroke-width=\"1.5\"{dash}/>",
                theme.edge
            );
            svg.push_str(&svg_arrow_head(x1, y, x2, y, theme.edge));
            if !msg.label.is_empty() {
                emit_seq_label(
                    &mut svg,
                    (x1 + x2) * 0.5,
                    y - 10.0,
                    &msg.label,
                    theme,
                    "middle",
                );
            }
        }
    }

    for ((p, &x), &w) in participants.iter().zip(&cx).zip(&widths) {
        emit_participant_box(&mut svg, p, x, top_y, w, box_h, theme);
        emit_participant_box(&mut svg, p, x, bot_y, w, box_h, theme);
    }

    svg.push_str("</svg>");
    RenderedDiagram {
        svg: svg.into_bytes(),
        width,
        height,
        kind: "Sequence",
    }
}

fn emit_seq_label(
    svg: &mut String,
    x: f32,
    y: f32,
    label: &str,
    theme: MermaidTheme,
    anchor: &str,
) {
    let pw = (label.chars().count() as f32 * 6.6 + 10.0).max(24.0);
    let rx = if anchor == "start" {
        x - 3.0
    } else {
        x - pw * 0.5
    };
    let _ = write!(
        svg,
        "<rect x=\"{rx:.1}\" y=\"{:.1}\" width=\"{pw:.1}\" height=\"16\" rx=\"3\" fill=\"{}\"/>",
        y - 8.0,
        theme.bg
    );
    let _ = write!(
        svg,
        "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" dominant-baseline=\"central\" fill=\"{}\" font-family=\"sans-serif\" font-size=\"11.5\">{}</text>",
        theme.text,
        escape_xml(label)
    );
}

fn emit_participant_box(
    svg: &mut String,
    p: &Participant,
    cx: f32,
    y: f32,
    w: f32,
    h: f32,
    theme: MermaidTheme,
) {
    let rx = if p.is_actor { "17" } else { "6" };
    let stroke = if p.is_actor {
        theme.accent
    } else {
        theme.node_stroke
    };
    let _ = write!(
        svg,
        "<rect x=\"{:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{rx}\" fill=\"{}\" stroke=\"{stroke}\" stroke-width=\"1.5\"/>",
        cx - w * 0.5,
        theme.node_fill
    );
    let _ = write!(
        svg,
        "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" dominant-baseline=\"central\" fill=\"{}\" font-family=\"sans-serif\" font-size=\"12.5\">{}</text>",
        y + h * 0.5,
        theme.text,
        escape_xml(&p.label)
    );
}
