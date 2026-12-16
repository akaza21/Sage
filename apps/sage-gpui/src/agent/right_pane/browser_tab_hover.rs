//! Inactive browser-tab hover preview card (`LL3`, `MM4`, `P2-1`, `P3-10`) and off-UI-thread
//! BGRA thumbnail capture/eviction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, ImageId, ImageSource, InteractiveElement as _, IntoElement as _,
    ObjectFit, ParentElement as _, RenderImage, Styled as _, StyledImage as _, Task, Window, div,
    img, prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, v_flex};

use crate::popover::{
    BoundsCell, PopoverPlacement, anchor_from_button_bounds, bounds_tracker, clamp_popover_rect,
};
use crate::state::RightPaneLens;
use crate::theme::SagePalette;

use super::AgentRightPane;

const THUMB_MAX_W: u32 = 440;
const THUMB_MAX_H: u32 = 248;

type HoverContextSig = (bool, Option<String>, RightPaneLens, Option<String>);

/// Groups all inactive-tab hover preview and async thumbnail state owned by `AgentRightPane`.
#[derive(Default)]
pub(super) struct BrowserHoverState {
    pub thumbnails: HashMap<u64, (ImageId, Arc<RenderImage>)>,
    pub thumb_tasks: HashMap<u64, Task<()>>,
    pub tab_bounds: HashMap<u64, BoundsCell>,
    pub preview_bounds: HashMap<u64, BoundsCell>,
    pub last_active_tab: Option<u64>,
    pub last_context_sig: Option<HoverContextSig>,
    pub hover_task: Option<(u64, Task<()>)>,
    pub hovered_tab: Option<u64>,
}

impl BrowserHoverState {
    pub(super) fn drop_all_thumbnails(&mut self, cx: &mut App) {
        for (_, (_, image)) in self.thumbnails.drain() {
            crate::editor::image_tab::drop_render_image(image, cx);
        }
    }
}

impl AgentRightPane {
    pub(super) fn dismiss_browser_tab_hover(&mut self, cx: &mut Context<Self>) {
        self.browser_hover.hover_task = None;
        if self.browser_hover.hovered_tab.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn sync_browser_tab_bounds_and_evict_closed(
        &mut self,
        open_ids: &HashSet<u64>,
        cx: &mut Context<Self>,
    ) {
        for &id in open_ids {
            self.browser_hover.tab_bounds.entry(id).or_default();
        }
        self.browser_hover
            .tab_bounds
            .retain(|id, _| open_ids.contains(id));
        self.browser_hover
            .preview_bounds
            .retain(|id, _| open_ids.contains(id));
        self.browser_hover
            .thumb_tasks
            .retain(|id, _| open_ids.contains(id));
        for (_, (_, old)) in self
            .browser_hover
            .thumbnails
            .extract_if(|id, _| !open_ids.contains(id))
        {
            crate::editor::image_tab::drop_render_image(old, cx);
        }
    }

    /// Captures and downscales a tab's last painted frame on a background thread once on
    /// deactivation, freeze/unload, or hover-start (never inside `render` — `P2-1`).
    pub(super) fn capture_browser_tab_thumbnail_async(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(frame_img) = self
            .browsers
            .get(&id)
            .and_then(|b| b.read(cx).preview_thumbnail())
        else {
            return;
        };
        let frame_id = frame_img.id;
        if self
            .browser_hover
            .thumbnails
            .get(&id)
            .is_some_and(|(prev_id, _)| *prev_id == frame_id)
        {
            return;
        }
        let svg = cx.svg_renderer();
        let task = cx.spawn(async move |this, cx| {
            let scaled = cx
                .background_executor()
                .spawn(async move {
                    crate::state::WorkbenchState::downscale_render_image(
                        &frame_img,
                        THUMB_MAX_W,
                        THUMB_MAX_H,
                        svg,
                    )
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_hover.thumb_tasks.remove(&id);
                if let Some(img) = scaled {
                    if !pane.state.read(cx).browser_tabs.iter().any(|t| t.id == id) {
                        crate::editor::image_tab::drop_render_image(img, cx);
                        return;
                    }
                    if let Some((_, old)) =
                        pane.browser_hover.thumbnails.insert(id, (frame_id, img))
                    {
                        crate::editor::image_tab::drop_render_image(old, cx);
                    }
                    cx.notify();
                }
            });
        });
        self.browser_hover.thumb_tasks.insert(id, task);
    }

    pub(super) fn browser_label_for_tab(
        &self,
        meta: &crate::state::BrowserTabMeta,
        cx: &Context<Self>,
    ) -> String {
        let pane = self.browsers.get(&meta.id).map(|b| b.read(cx));
        if let Some(t) = pane
            .and_then(|b| b.tab_title())
            .or_else(|| meta.title.clone())
            .filter(|t| !t.trim().is_empty())
        {
            return t;
        }
        pane.and_then(|b| b.current_url().map(str::to_owned))
            .or_else(|| meta.url.clone())
            .map(|u| crate::browser::format_display_url(&u, false))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "Browser".to_owned())
    }
}

/// Renders the ChatGPT-style dark rounded hover preview card anchored directly under the hovered
/// inactive browser tab (`LL3`/`P3-11`/`MM4`/`P3-10`, ref `16-tab-hover-preview.png`).
/// Does not register in `PopoverDismissRegistry` so Escape in composer/address bar is never stolen.
pub(super) fn render_browser_tab_hover_preview(
    pane: &mut AgentRightPane,
    window: &Window,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> Option<AnyElement> {
    let bid = pane.browser_hover.hovered_tab?;
    let s = pane.state.read(cx);
    let has_popover = pane.open_popover.is_some()
        || pane.file_context_menu.is_some()
        || s.overlay.is_some()
        || matches!(s.right_pane_lens, RightPaneLens::Browser(aid) if pane
            .browsers
            .get(&aid)
            .is_some_and(|b| b.read(cx).has_open_popover()));
    let pointer_left = pane
        .browser_hover
        .tab_bounds
        .get(&bid)
        .and_then(|c| c.get())
        .is_some_and(|b| !b.contains(&window.mouse_position()));
    if has_popover || pointer_left || s.right_pane_lens == RightPaneLens::Browser(bid) {
        pane.browser_hover.hovered_tab = None;
        pane.browser_hover.hover_task = None;
        return None;
    }
    let meta = s.browser_tab_meta(bid)?;
    let title = pane.browser_label_for_tab(meta, cx);
    let url = pane
        .browsers
        .get(&bid)
        .and_then(|b| b.read(cx).current_url().map(str::to_owned))
        .or_else(|| meta.url.clone());
    let host = url
        .as_deref()
        .map(|u| crate::browser::format_display_url(u, false))
        .filter(|h| !h.is_empty());
    let thumb = pane
        .browser_hover
        .thumbnails
        .get(&bid)
        .map(|(_, image)| Arc::clone(image));
    let preview_cell = pane
        .browser_hover
        .preview_bounds
        .entry(bid)
        .or_default()
        .clone();
    let card_h = preview_cell
        .get()
        .map(|b| f32::from(b.size.height))
        .filter(|h| *h > 16.0)
        .unwrap_or(if thumb.is_some() { 184.0 } else { 54.0 });
    let card = v_flex()
        .id("rp-browser-tab-hover-preview")
        .debug_selector(|| "rp-browser-tab-hover-preview".into())
        .relative()
        .w(px(236.0))
        .p(px(8.0))
        .gap(px(6.0))
        .rounded(px(10.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_md()
        .child(bounds_tracker(preview_cell))
        .child(
            v_flex()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_semibold()
                        .text_color(p.text_primary)
                        .truncate()
                        .child(title),
                )
                .when_some(host, |col, h| {
                    col.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .truncate()
                            .child(h),
                    )
                }),
        )
        .when_some(thumb, |col, image| {
            col.child(
                div()
                    .id("rp-browser-tab-hover-thumb")
                    .debug_selector(|| "rp-browser-tab-hover-thumb".into())
                    .w(px(220.0))
                    .h(px(124.0))
                    .rounded(px(6.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(p.hairline)
                    .child(
                        img(ImageSource::Render(image))
                            .w(px(220.0))
                            .h(px(124.0))
                            .object_fit(ObjectFit::Cover),
                    ),
            )
        });
    let (left, top) = if let Some(root) = pane.root_bounds.get() {
        let (rx, ry) = (f32::from(root.origin.x), f32::from(root.origin.y));
        let fallback_cell = BoundsCell::default();
        let tab_cell = pane.browser_hover.tab_bounds.get(&bid);
        let anchor = anchor_from_button_bounds(
            tab_cell.unwrap_or(&fallback_cell),
            gpui::point(px(rx + 12.0), px(ry + 22.0)),
        );
        let pos = clamp_popover_rect(PopoverPlacement {
            anchor,
            width: 236.0,
            height: card_h,
            viewport_w: rx + f32::from(root.size.width),
            viewport_h: ry + f32::from(root.size.height),
            container_origin: (rx, ry),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: tab_cell.is_some(),
            gap_above: 6.0,
            gap_below: 6.0,
        });
        (pos.left, pos.top)
    } else {
        (12.0, 42.0)
    };
    Some(
        div()
            .id("rp-browser-tab-hover-host")
            .absolute()
            .top(px(top))
            .left(px(left))
            .occlude()
            .child(card)
            .into_any_element(),
    )
}
