//! Pure-Rust bounded callout layout and text wrapping for zoomed-out huge diagrams (`DIAGRAM-FIT-3`).

use super::hit_index::DiagramHitBox;

pub(super) const CALLOUT_MARGIN_PX: f32 = 8.0;
pub(super) const CALLOUT_CURSOR_GAP_PX: f32 = 14.0;
pub(super) const CALLOUT_MAX_WIDTH_PX: f32 = 280.0;
pub(super) const CALLOUT_MAX_HEIGHT_PX: f32 = 220.0;
const CALLOUT_MAX_LINES: usize = 6;

fn pick_axis(cursor: f32, size: f32, extent: f32, margin: f32) -> f32 {
    let after = cursor + CALLOUT_CURSOR_GAP_PX;
    let before = cursor - CALLOUT_CURSOR_GAP_PX - size;
    let raw = if after + size <= extent - margin {
        after
    } else if before >= margin {
        before
    } else if (extent - cursor) >= cursor {
        after
    } else {
        before
    };
    raw.clamp(margin, (extent - margin - size).max(margin))
}

/// Pure callout placement clamped strictly inside `stage_size` with `8 px` margin,
/// auto-flipping across cursor quadrants so it never clips on desktop or narrow stages.
pub(super) fn compute_callout_rect(
    stage_pos: (f32, f32),
    stage_size: (f32, f32),
    card_size: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (sw, sh) = (stage_size.0.max(1.0), stage_size.1.max(1.0));
    let m = CALLOUT_MARGIN_PX.min(sw * 0.25).min(sh * 0.25);
    let cw = card_size.0.clamp(1.0, (sw - m * 2.0).max(1.0));
    let ch = card_size.1.clamp(1.0, (sh - m * 2.0).max(1.0));
    let cx = if stage_pos.0.is_finite() {
        stage_pos.0
    } else {
        sw * 0.5
    };
    let cy = if stage_pos.1.is_finite() {
        stage_pos.1
    } else {
        sh * 0.5
    };
    (pick_axis(cx, cw, sw, m), pick_axis(cy, ch, sh, m), cw, ch)
}

fn char_px(c: char, fp: f32) -> f32 {
    match c {
        c if (c as u32) >= 0x1100 => fp * 1.04,
        'W' | 'M' | 'Q' | 'G' | 'O' | '@' => fp * 0.76,
        _ => fp * 0.58,
    }
}

fn est_px(s: &str, fp: f32) -> f32 {
    s.chars().map(|c| char_px(c, fp)).sum()
}

fn ellipsize(s: &str, max_px: f32, fp: f32) -> String {
    let (budget, mut acc, mut out) = ((max_px - fp * 0.9).max(fp), 0.0f32, String::new());
    for c in s.chars() {
        let w = char_px(c, fp);
        if acc + w > budget && !out.is_empty() {
            out.push('…');
            return out;
        }
        acc += w;
        out.push(c);
    }
    out
}

fn wrap_bounded_lines(title: &str, inner_w: f32, max_lines: usize) -> Vec<String> {
    let (mut out, mut clipped) = (Vec::new(), false);
    'all: for raw in title.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (mut cur, mut w) = (String::new(), 0.0f32);
        for ch in raw.chars() {
            let cw = char_px(ch, 12.5);
            if w + cw > inner_w && !cur.is_empty() {
                if out.len() + 1 >= max_lines {
                    clipped = true;
                    out.push(ellipsize(&cur, inner_w, 12.5));
                    break 'all;
                }
                out.push(std::mem::take(&mut cur));
                w = 0.0;
            }
            cur.push(ch);
            w += cw;
        }
        if !cur.is_empty() {
            if out.len() >= max_lines {
                clipped = true;
                break;
            }
            out.push(cur);
        }
    }
    if clipped
        && let Some(last) = out.last_mut()
        && !last.ends_with('…')
    {
        *last = ellipsize(last, (inner_w - 10.0).max(20.0), 12.5);
    }
    out
}

/// Pure callout layout returning `(clamped_rect, bounded_lines)` with hard vertical cap
/// `(stage_h - 16).clamp(48, 220)` so CJK, long, and multi-line labels never overflow or clip.
pub(super) fn layout_callout_card(
    hb: &DiagramHitBox,
    stage_pos: (f32, f32),
    stage_size: (f32, f32),
    fit_mode: bool,
) -> ((f32, f32, f32, f32), Vec<String>) {
    let eb = hb
        .parent_subgraph
        .as_deref()
        .filter(|s| !s.is_empty() && *s != hb.title.as_str());
    let max_w = (stage_size.0 - CALLOUT_MARGIN_PX * 2.0)
        .clamp(96.0, CALLOUT_MAX_WIDTH_PX)
        .min((stage_size.0 - 4.0).max(48.0));
    let max_h = (stage_size.1 - CALLOUT_MARGIN_PX * 2.0)
        .clamp(48.0, CALLOUT_MAX_HEIGHT_PX)
        .min((stage_size.1 - 4.0).max(32.0));
    let (eb_h, hint_h) = (
        if eb.is_some() { 17.0 } else { 0.0 },
        if fit_mode { 16.0 } else { 0.0 },
    );
    let max_lines =
        (((max_h - 16.0 - eb_h - hint_h) / 16.5).floor() as usize).clamp(1, CALLOUT_MAX_LINES);
    let lines = wrap_bounded_lines(&hb.title, (max_w - 22.0).max(40.0), max_lines);
    let body_w = lines
        .iter()
        .map(|l| est_px(l, 12.5))
        .chain(eb.map(|s| est_px(s, 10.5)))
        .chain(fit_mode.then_some(136.0))
        .fold(90.0f32, f32::max);
    let cw = (body_w + 22.0).clamp(112.0_f32.min(max_w), max_w);
    let n = lines.len() + usize::from(eb.is_some()) + usize::from(fit_mode);
    let ch = (16.0
        + lines.len().max(1) as f32 * 16.5
        + n.saturating_sub(1) as f32 * 3.0
        + eb_h
        + hint_h)
        .min(max_h);
    (compute_callout_rect(stage_pos, stage_size, (cw, ch)), lines)
}
