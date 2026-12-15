//! Pure viewport reading-anchor target selection and text-probe range helpers (`V4`).

use std::ops::Range;

use gpui::{App, Entity, ScrollHandle};
use gpui_component::text::TextViewState;

use super::find_registry::RenderedFindRegistry;
use super::selectable_md::{ChatScopeSlot, SelectionScope};

#[derive(Clone)]
pub(super) enum ScrollAnchorTarget {
    TextLine {
        item_id: String,
        seg_idx: usize,
        range: Range<usize>,
        dy_from_vp_top: f32,
        fallback_fraction: f32,
    },
    TextView {
        item_id: String,
        seg_idx: usize,
        intra_fraction: f32,
    },
    ScrollChild {
        child_idx: usize,
        intra_fraction: f32,
    },
}

pub(super) type ProbeCandidate = (String, usize, Entity<TextViewState>, usize);

pub(super) fn pick_probe_range(text: &str, est_byte: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let mut idx = est_byte.min(text.len().saturating_sub(1));
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    let start = text[idx..]
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|(off, _)| idx + off)
        .or_else(|| {
            text[..idx]
                .char_indices()
                .rev()
                .find(|(_, ch)| !ch.is_whitespace())
                .map(|(off, _)| off)
        })?;
    let mut end = start;
    for (off, ch) in text[start..].char_indices() {
        if ch == '\n' || off >= 12 {
            break;
        }
        end = start + off + ch.len_utf8();
    }
    (end > start).then_some(start..end)
}

pub(super) fn anchor_fraction(vp_top: f32, target_top: f32, target_h: f32) -> f32 {
    if target_h <= 1.0 {
        0.0
    } else {
        ((vp_top - target_top) / target_h).clamp(0.0, 1.0)
    }
}

pub(super) fn capture_anchor_target(
    scroll_handle: &ScrollHandle,
    child_count: usize,
    slot_tag: &str,
    cx: &App,
) -> (Option<ScrollAnchorTarget>, Option<ProbeCandidate>) {
    let vp_top = f32::from(scroll_handle.bounds().top());
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let mut best_tv: Option<(f32, String, usize, f32, Entity<TextViewState>)> = None;
    for (item_id, seg_idx, tv) in RenderedFindRegistry::all_views_in_scope(scope, cx) {
        let b = tv.read(cx).bounds();
        let (top, h) = (f32::from(b.top()), f32::from(b.size.height));
        if h <= 1.0 || top + h <= vp_top {
            continue;
        }
        let frac = anchor_fraction(vp_top, top, h);
        let straddles = top <= vp_top;
        let better = best_tv.as_ref().is_none_or(|(best_top, ..)| {
            let best_straddles = *best_top <= vp_top;
            if straddles != best_straddles {
                straddles
            } else if straddles {
                top > *best_top
            } else {
                top < *best_top
            }
        });
        if better {
            best_tv = Some((top, item_id, seg_idx, frac, tv));
        }
    }
    if let Some((top, item_id, seg_idx, intra_fraction, tv)) = best_tv
        && top <= vp_top + 24.0
    {
        let rendered_len = tv.read(cx).rendered_text().len();
        let est_byte = ((intra_fraction * rendered_len as f32).round() as usize)
            .min(rendered_len.saturating_sub(1));
        return (
            Some(ScrollAnchorTarget::TextView {
                item_id: item_id.clone(),
                seg_idx,
                intra_fraction,
            }),
            (rendered_len > 0).then_some((item_id, seg_idx, tv, est_byte)),
        );
    }
    for child_idx in 0..child_count {
        if let Some(b) = scroll_handle.bounds_for_item(child_idx) {
            let (top, h) = (f32::from(b.top()), f32::from(b.size.height));
            if h > 1.0 && top + h > vp_top {
                return (
                    Some(ScrollAnchorTarget::ScrollChild {
                        child_idx,
                        intra_fraction: anchor_fraction(vp_top, top, h),
                    }),
                    None,
                );
            }
        }
    }
    (None, None)
}
