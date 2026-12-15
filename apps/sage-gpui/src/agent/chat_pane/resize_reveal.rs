//! Line-level `TextView::on_reveal` probe and post-resize scroll restoration for `ResizeScrollTracker`.

use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

use gpui::{App, Bounds, Entity, Global, Pixels, ScrollHandle, WeakEntity, Window};
use gpui_component::text::TextViewState;

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::resize_target::{ScrollAnchorTarget, anchor_fraction, pick_probe_range};
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner};
use super::selectable_md::{ChatScopeSlot, SelectionScope};

const LINE_PROBE_TOLERANCE_PX: f32 = 14.0;
const MAX_LINE_PROBE_STEPS: u8 = 4;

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
        seq: u64,
        started_at: Instant,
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

    fn take_restore_if_seq(scope: SelectionScope, seq: u64, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let pending = &mut cx.global_mut::<Self>().pending;
        if matches!(
            pending.get(&scope),
            Some(RevealIntercept::RestoreLine { seq: s, .. }) if *s == seq
        ) {
            pending.remove(&scope);
            true
        } else {
            false
        }
    }

    pub(super) fn clear(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().pending.remove(&scope);
        }
    }

    fn clear_restore(scope: SelectionScope, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let pending = &mut cx.global_mut::<Self>().pending;
        if matches!(
            pending.get(&scope),
            Some(RevealIntercept::RestoreLine { .. })
        ) {
            pending.remove(&scope);
        }
    }
}

pub(super) fn clear_reveal_intercept(scope: SelectionScope, cx: &mut App) {
    ResizeRevealBridge::clear(scope, cx);
}

pub(super) fn clear_restore_intercept(scope: SelectionScope, cx: &mut App) {
    ResizeRevealBridge::clear_restore(scope, cx);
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
            started_at,
            ..
        } => {
            let max_y = f32::from(handle.max_offset().y).abs();
            let cur = handle.offset();
            let delta_y = f32::from(line_bounds.top()) - (vp_top + target_dy_from_vp_top);
            let next_y = (f32::from(cur.y) - delta_y).clamp(-max_y.max(0.0), 0.0);
            if TranscriptScrollOwner::apply_offset(
                scope,
                handle,
                ScrollWriteKind::ResizeRestore { started_at },
                next_y,
                cx,
            ) {
                window.refresh();
            }
            let settled_w = f32::from(handle.bounds().size.width);
            let settled_y = f32::from(handle.offset().y);
            cx.defer(move |cx| {
                let _ = pane.update(cx, |this, _| {
                    this.follow_bottom.sync_offset((-settled_y).max(0.0));
                    this.resize_anchor.finish_restore(settled_w, settled_y);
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

pub(super) struct AnchorRestoreRequest<'a> {
    pub pane: &'a Entity<ChatPane>,
    pub handle: &'a ScrollHandle,
    pub slot_tag: &'a str,
    pub target: &'a ScrollAnchorTarget,
    pub restore_seq: u64,
    pub started_at: Instant,
}

pub(super) fn trigger_anchor_restore(
    req: AnchorRestoreRequest<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let AnchorRestoreRequest {
        pane,
        handle,
        slot_tag,
        target,
        restore_seq,
        started_at,
    } = req;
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
                seq: restore_seq,
                started_at,
            },
            cx,
        );
        if tv.update(cx, |s, cx| s.reveal_range(range.clone(), cx).is_ok()) {
            // `gpui-base` only fires `on_reveal` when the target line is hidden. If a small
            // width change leaves the line visible, settle on the next frame via fallback so
            // `restore_pending` always clears and follow-bottom resumes when scrolled down (`X1`).
            let (weak, h_next, target_next) = (pane.downgrade(), handle.clone(), target.clone());
            window.on_next_frame(move |window, cx| {
                if !ResizeRevealBridge::take_restore_if_seq(scope, restore_seq, cx) {
                    return;
                }
                let (w, y) =
                    restore_fallback_offset(&h_next, scope, &target_next, started_at, window, cx);
                let _ = weak.update(cx, |this, _| {
                    this.follow_bottom.sync_offset((-y).max(0.0));
                    this.resize_anchor.finish_restore(w, y);
                });
            });
            window.refresh();
            return;
        }
        ResizeRevealBridge::clear(scope, cx);
    }
    let (w, y) = restore_fallback_offset(handle, scope, target, started_at, window, cx);
    pane.update(cx, |this, _| {
        this.follow_bottom.sync_offset((-y).max(0.0));
        this.resize_anchor.finish_restore(w, y);
    });
}

/// Whole-answer fraction fallback used when `on_reveal` does not fire (either because
/// `gpui-base`'s `reveal_range` saw the target line was already visible after a small width
/// change, or because no individual line in the `TextView` was measurable yet) (`Y4`).
fn restore_fallback_offset(
    handle: &ScrollHandle,
    scope: SelectionScope,
    target: &ScrollAnchorTarget,
    started_at: Instant,
    window: &mut Window,
    cx: &mut App,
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
    if let Some((top, h, frac)) = resolved
        && h > 1.0
    {
        let desired_y = top + frac.clamp(0.0, 1.0) * h.max(0.0);
        let next = (f32::from(cur.y) - (desired_y - vp_top)).clamp(-max_y.max(0.0), 0.0);
        if TranscriptScrollOwner::apply_offset(
            scope,
            handle,
            ScrollWriteKind::ResizeRestore { started_at },
            next,
            cx,
        ) {
            window.refresh();
        }
    }
    (
        f32::from(handle.bounds().size.width),
        f32::from(handle.offset().y),
    )
}
