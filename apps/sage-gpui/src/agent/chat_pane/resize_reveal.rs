//! Line-level `TextView::on_reveal` probe and post-resize scroll restoration for `ResizeScrollTracker`.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{App, Bounds, Entity, Global, Pixels, ScrollHandle, WeakEntity, Window, point, px};
use gpui_component::text::TextViewState;

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::selectable_md::{ChatScopeSlot, SelectionScope};

const LINE_PROBE_TOLERANCE_PX: f32 = 14.0;
const MAX_LINE_PROBE_STEPS: u8 = 4;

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

pub(super) enum RevealIntercept {
    ProbeLine {
        pane: WeakEntity<ChatPane>,
        item_id: String,
        seg_idx: usize,
        range: Range<usize>,
        step: u8,
    },
    RestoreLine {
        pane: WeakEntity<ChatPane>,
        target_dy_from_vp_top: f32,
    },
}

#[derive(Default)]
struct ResizeRevealBridge {
    pending: HashMap<SelectionScope, RevealIntercept>,
}

impl Global for ResizeRevealBridge {}

impl ResizeRevealBridge {
    pub(super) fn set(scope: SelectionScope, intercept: RevealIntercept, cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>().pending.insert(scope, intercept);
    }

    fn take(scope: SelectionScope, cx: &mut App) -> Option<RevealIntercept> {
        cx.has_global::<Self>()
            .then(|| cx.global_mut::<Self>().pending.remove(&scope))
            .flatten()
    }

    pub(super) fn clear(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().pending.remove(&scope);
        }
    }
}

pub(super) fn clear_reveal_intercept(scope: SelectionScope, cx: &mut App) {
    ResizeRevealBridge::clear(scope, cx);
}

pub(super) fn set_reveal_intercept(
    scope: SelectionScope,
    intercept: RevealIntercept,
    cx: &mut App,
) {
    ResizeRevealBridge::set(scope, intercept, cx);
}

/// Intercepts `TextView::on_reveal` for silent line probing and post-resize restoration;
/// returns `false` for normal Find-in-chat reveals.
pub(super) fn handle_markdown_reveal(
    scope: SelectionScope,
    handle: &ScrollHandle,
    line_bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(intercept) = ResizeRevealBridge::take(scope, cx) else {
        return false;
    };
    let vp_top = f32::from(handle.bounds().top());
    match intercept {
        RevealIntercept::ProbeLine {
            pane,
            item_id,
            seg_idx,
            range,
            step,
        } => {
            let dy = f32::from(line_bounds.top()) - vp_top;
            let (next_probe, fallback_fraction) = compute_probe_step(
                ProbeStepInput {
                    scope,
                    item_id: &item_id,
                    seg_idx,
                    range: &range,
                    step,
                    vp_top,
                    dy,
                },
                cx,
            );
            cx.defer(move |cx| {
                if let Some((tv, next_range)) = next_probe {
                    let arm = RevealIntercept::ProbeLine {
                        pane: pane.clone(),
                        item_id: item_id.clone(),
                        seg_idx,
                        range: next_range.clone(),
                        step: step + 1,
                    };
                    ResizeRevealBridge::set(scope, arm, cx);
                    tv.update(cx, |s, cx| {
                        let _ = s.reveal_range(next_range, cx);
                    });
                } else {
                    let _ = pane.update(cx, |this, _| {
                        this.resize_anchor.commit_line_anchor(
                            this.follow_bottom.is_following(),
                            ScrollAnchorTarget::TextLine {
                                item_id,
                                seg_idx,
                                range,
                                dy_from_vp_top: dy,
                                fallback_fraction,
                            },
                        );
                    });
                }
            });
            true
        }
        RevealIntercept::RestoreLine {
            pane,
            target_dy_from_vp_top,
        } => {
            let max_y = f32::from(handle.max_offset().y).abs();
            let cur = handle.offset();
            let delta_y = f32::from(line_bounds.top()) - (vp_top + target_dy_from_vp_top);
            let next_y = (f32::from(cur.y) - delta_y).clamp(-max_y.max(0.0), 0.0);
            if (next_y - f32::from(cur.y)).abs() > 0.5 {
                handle.set_offset(point(cur.x, px(next_y)));
                window.refresh();
            }
            let settled_w = f32::from(handle.bounds().size.width);
            cx.defer(move |cx| {
                let _ = pane.update(cx, |this, _| {
                    this.follow_bottom.sync_offset((-next_y).max(0.0));
                    this.resize_anchor.finish_restore(settled_w, next_y);
                });
            });
            true
        }
    }
}

type NextLineProbe = (Entity<TextViewState>, Range<usize>);

struct ProbeStepInput<'a> {
    scope: SelectionScope,
    item_id: &'a str,
    seg_idx: usize,
    range: &'a Range<usize>,
    step: u8,
    vp_top: f32,
    dy: f32,
}

fn compute_probe_step(input: ProbeStepInput<'_>, cx: &App) -> (Option<NextLineProbe>, f32) {
    let Some((_, tv)) = RenderedFindRegistry::views_for_item(input.scope, input.item_id, cx)
        .into_iter()
        .find(|(idx, _)| *idx == input.seg_idx)
    else {
        return (None, 0.0);
    };
    let tv_read = tv.read(cx);
    let b = tv_read.bounds();
    let tv_h = f32::from(b.size.height);
    let frac = anchor_fraction(input.vp_top, f32::from(b.top()), tv_h);
    if input.dy.abs() <= LINE_PROBE_TOLERANCE_PX
        || input.step >= MAX_LINE_PROBE_STEPS
        || tv_h <= 1.0
    {
        return (None, frac);
    }
    let rendered = tv_read.rendered_text();
    let text = rendered.as_str();
    if text.is_empty() {
        return (None, frac);
    }
    let delta_bytes = (-input.dy / tv_h * text.len() as f32).round() as isize;
    let target = (input.range.start as isize + delta_bytes)
        .clamp(0, text.len().saturating_sub(1) as isize) as usize;
    let next = pick_probe_range(text, target)
        .filter(|r| r != input.range)
        .map(|r| (tv.clone(), r));
    (next, frac)
}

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

fn anchor_fraction(vp_top: f32, target_top: f32, target_h: f32) -> f32 {
    if target_h <= 1.0 {
        0.0
    } else {
        ((vp_top - target_top) / target_h).clamp(0.0, 1.0)
    }
}

pub(super) fn trigger_anchor_restore(
    pane: &Entity<ChatPane>,
    handle: &ScrollHandle,
    slot_tag: &str,
    target: &ScrollAnchorTarget,
    window: &mut Window,
    cx: &mut App,
) {
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    if let ScrollAnchorTarget::TextLine {
        item_id,
        seg_idx,
        range,
        dy_from_vp_top,
        ..
    } = target
        && let Some((_, tv)) = RenderedFindRegistry::views_for_item(scope, item_id, cx)
            .into_iter()
            .find(|(idx, _)| idx == seg_idx)
    {
        ResizeRevealBridge::set(
            scope,
            RevealIntercept::RestoreLine {
                pane: pane.downgrade(),
                target_dy_from_vp_top: *dy_from_vp_top,
            },
            cx,
        );
        if tv.update(cx, |s, cx| s.reveal_range(range.clone(), cx).is_ok()) {
            window.refresh();
            return;
        }
        ResizeRevealBridge::clear(scope, cx);
    }
    let (w, y) = restore_fallback_offset(handle, scope, target, window, cx);
    pane.update(cx, |this, _| {
        this.follow_bottom.sync_offset((-y).max(0.0));
        this.resize_anchor.finish_restore(w, y);
    });
}

pub(super) type ProbeCandidate = (String, usize, Entity<TextViewState>, usize);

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

fn restore_fallback_offset(
    handle: &ScrollHandle,
    scope: SelectionScope,
    target: &ScrollAnchorTarget,
    window: &mut Window,
    cx: &App,
) -> (f32, f32) {
    let vp_top = f32::from(handle.bounds().top());
    let max_y = f32::from(handle.max_offset().y).abs();
    let cur = handle.offset();
    let resolved = match target {
        ScrollAnchorTarget::TextLine {
            item_id,
            seg_idx,
            fallback_fraction,
            ..
        }
        | ScrollAnchorTarget::TextView {
            item_id,
            seg_idx,
            intra_fraction: fallback_fraction,
        } => RenderedFindRegistry::views_for_item(scope, item_id, cx)
            .into_iter()
            .find(|(idx, _)| idx == seg_idx)
            .map(|(_, tv)| {
                let b = tv.read(cx).bounds();
                (
                    f32::from(b.top()),
                    f32::from(b.size.height),
                    *fallback_fraction,
                )
            }),
        ScrollAnchorTarget::ScrollChild {
            child_idx,
            intra_fraction,
        } => handle.bounds_for_item(*child_idx).map(|b| {
            (
                f32::from(b.top()),
                f32::from(b.size.height),
                *intra_fraction,
            )
        }),
    };
    let next_y = if let Some((top, h, frac)) = resolved
        && h > 1.0
    {
        let desired_y = top + frac.clamp(0.0, 1.0) * h.max(0.0);
        let next = (f32::from(cur.y) - (desired_y - vp_top)).clamp(-max_y.max(0.0), 0.0);
        if (next - f32::from(cur.y)).abs() > 0.5 {
            handle.set_offset(point(cur.x, px(next)));
            window.refresh();
        }
        next
    } else {
        f32::from(cur.y)
    };
    (f32::from(handle.bounds().size.width), next_y)
}
