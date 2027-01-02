use gpui::{AnyElement, FontWeight, IntoElement as _, ParentElement as _, Styled as _, px};
use gpui::{InteractiveElement as _, prelude::FluentBuilder as _};
use gpui_component::v_flex;

use super::hit_index::DiagramHitBox;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::words;

const MARGIN: f32 = 8.0;
const CURSOR_GAP: f32 = 14.0;
const PADDING: (f32, f32) = (11.0, 8.0);
const GAP: f32 = 3.0;
const TITLE_FONT: f32 = 12.5;
const TITLE_LINE: f32 = 16.5;
const PARENT_LINE: f32 = 17.0;
const HINT_LINE: f32 = 16.0;
const HINT_WIDTH: f32 = 136.0;
const MAX_LINES: usize = 6;

fn estimated_width(text: &str, font: f32) -> f32 {
    let width = |c| match c {
        '\u{1100}'.. => 1.04,
        'W' | 'M' | 'Q' | 'G' | 'O' | '@' => 0.76,
        _ => 0.58,
    };
    text.chars().map(width).sum::<f32>() * font
}

fn wrapped(title: &str, room: f32, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in title.lines() {
        let mut line = String::new();
        for c in paragraph.chars() {
            line.push(c);
            if line.len() > c.len_utf8() && estimated_width(&line, TITLE_FONT) > room {
                line.pop();
                lines.push(std::mem::replace(&mut line, c.into()));
            }
        }
        lines.push(line);
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                while estimated_width(last, TITLE_FONT) + TITLE_FONT > room && last.pop().is_some()
                {
                }
                last.push('…');
            }
            break;
        }
    }
    lines
}

fn beside_cursor(cursor: f32, side: f32, stage: f32) -> f32 {
    let (after, before) = (cursor + CURSOR_GAP, cursor - CURSOR_GAP - side);
    let fits_after = after + side <= stage - MARGIN;
    let at = if fits_after || (before < MARGIN && stage - cursor >= cursor) {
        after
    } else {
        before
    };
    at.clamp(MARGIN, (stage - MARGIN - side).max(MARGIN))
}

pub(super) fn render_hover_callout(
    part: &DiagramHitBox,
    cursor: (f32, f32),
    (stage_w, stage_h): (f32, f32),
    hint_label: Option<&'static str>,
    p: SagePalette,
) -> AnyElement {
    let parent = part.parent_subgraph.as_deref();
    let parent = parent.filter(|parent| *parent != part.title);
    let max_w = (stage_w - MARGIN * 2.0).clamp(96.0, 280.0);
    let max_h = (stage_h - MARGIN * 2.0).clamp(48.0, 220.0);
    let around_title = PADDING.1 * 2.0
        + parent.map_or(0.0, |_| PARENT_LINE + GAP)
        + if hint_label.is_some() {
            HINT_LINE + GAP
        } else {
            0.0
        };
    let max_lines = ((max_h - around_title + GAP) / (TITLE_LINE + GAP)) as usize;
    let room = max_w - PADDING.0 * 2.0;
    let lines = wrapped(&part.title, room, max_lines.clamp(1, MAX_LINES));

    let titles = lines.iter().map(|line| estimated_width(line, TITLE_FONT));
    let widest = titles
        .chain(parent.map(|parent| estimated_width(parent, 10.5)))
        .chain(hint_label.map(|_| HINT_WIDTH))
        .fold(90.0, f32::max);
    let width = widest.min(room) + PADDING.0 * 2.0;
    let height = around_title + lines.len() as f32 * (TITLE_LINE + GAP) - GAP;
    v_flex()
        .debug_selector(|| "diag-hover-callout".to_owned())
        .absolute()
        .left(px(beside_cursor(cursor.0, width, stage_w)))
        .top(px(beside_cursor(cursor.1, height, stage_h)))
        .w(px(width))
        .overflow_hidden()
        .px(px(PADDING.0 - 1.0))
        .py(px(PADDING.1 - 1.0))
        .gap(px(GAP))
        .rounded(px(8.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_md()
        .when_some(parent, |card, parent| {
            card.child(
                words(10.5, p.text_muted, parent.to_owned())
                    .line_height(px(PARENT_LINE))
                    .flex_shrink_0()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate(),
            )
        })
        .children(lines.into_iter().map(|line| {
            words(TITLE_FONT, p.text_primary, line)
                .line_height(px(TITLE_LINE))
                .flex_shrink_0()
                .truncate()
        }))
        .when_some(hint_label, |card, hint| {
            card.child(
                words(10.0, p.text_muted, hint)
                    .line_height(px(HINT_LINE))
                    .flex_shrink_0()
                    .debug_selector(|| "diag-hover-callout-hint".to_owned()),
            )
        })
        .into_any_element()
}
