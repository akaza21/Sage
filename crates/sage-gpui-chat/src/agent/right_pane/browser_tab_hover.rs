//! Inactive browser-tab hover preview card (`LL3`, `MM4`, `P2-1`, `P3-10`) and off-UI-thread
//! BGRA thumbnail capture/eviction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, ImageId, ImageSource, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, RenderImage, Styled as _, StyledImage as _,
    Task, Window, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, v_flex};

use sage_gpui_core::browser::{BrowserPane, downscale_render_image, format_display_url};
use sage_gpui_core::image_helpers::drop_render_image;
use sage_gpui_core::popover::{
    BoundsCell, PopoverPlacement, anchor_from_button_bounds, bounds_tracker, clamp_popover_rect,
};
use sage_gpui_core::state::{BrowserTabMeta, RightPaneLens};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::words;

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
            drop_render_image(image, cx);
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
        let hover = &mut self.browser_hover;
        hover.tab_bounds.retain(|id, _| open_ids.contains(id));
        hover.preview_bounds.retain(|id, _| open_ids.contains(id));
        hover.thumb_tasks.retain(|id, _| open_ids.contains(id));
        let closed = hover.thumbnails.extract_if(|id, _| !open_ids.contains(id));
        for (_, (_, image)) in closed {
            drop_render_image(image, cx);
        }
    }

    /// Captures and downscales a tab's last painted frame on a background thread once on
    /// deactivation, freeze/unload, or hover-start (never inside `render` — `P2-1`).
    pub(super) fn capture_browser_tab_thumbnail_async(&mut self, id: u64, cx: &mut Context<Self>) {
        let browser = self.browsers.get(&id);
        let Some(frame) = browser.and_then(|browser| browser.read(cx).preview_thumbnail()) else {
            return;
        };
        let frame_id = frame.id;
        let kept = self.browser_hover.thumbnails.get(&id);
        if kept.is_some_and(|(kept_id, _)| *kept_id == frame_id) {
            return;
        }
        let svg = cx.svg_renderer();
        let task = cx.spawn(async move |this, cx| {
            let scaled = cx.background_spawn(async move {
                downscale_render_image(&frame, THUMB_MAX_W, THUMB_MAX_H, svg)
            });
            let scaled = scaled.await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_hover.thumb_tasks.remove(&id);
                let Some(image) = scaled else {
                    return;
                };
                if pane.state.read(cx).browser_tab_meta(id).is_none() {
                    return drop_render_image(image, cx);
                }
                let thumbnails = &mut pane.browser_hover.thumbnails;
                if let Some((_, old)) = thumbnails.insert(id, (frame_id, image)) {
                    drop_render_image(old, cx);
                }
                cx.notify();
            });
        });
        self.browser_hover.thumb_tasks.insert(id, task);
    }

    pub(super) fn browser_label_for_tab(
        &self,
        meta: &BrowserTabMeta,
        cx: &Context<Self>,
    ) -> String {
        let pane = self.browsers.get(&meta.id).map(|b| b.read(cx));
        let title = pane.and_then(BrowserPane::tab_title);
        (title.or_else(|| meta.title.clone()))
            .filter(|title| !title.trim().is_empty())
            .or_else(|| self.address_of_tab(meta, cx))
            .unwrap_or_else(|| "New tab".to_owned())
    }

    fn address_of_tab(&self, meta: &BrowserTabMeta, cx: &Context<Self>) -> Option<String> {
        let pane = self.browsers.get(&meta.id).map(|browser| browser.read(cx));
        let url = (pane.and_then(BrowserPane::current_url)).or(meta.url.as_deref())?;
        Some(format_display_url(url, false)).filter(|address| !address.is_empty())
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
        || s.is_covered()
        || matches!(s.right_pane_lens, RightPaneLens::Browser(aid) if pane
            .browsers
            .get(&aid)
            .is_some_and(|b| b.read(cx).has_open_popover()));
    let tab = pane.browser_hover.tab_bounds.get(&bid);
    let pointer_left = (tab.and_then(|tab| tab.get()))
        .is_some_and(|bounds| !bounds.contains(&window.mouse_position()));
    if has_popover || pointer_left || s.right_pane_lens == RightPaneLens::Browser(bid) {
        pane.browser_hover.hovered_tab = None;
        pane.browser_hover.hover_task = None;
        return None;
    }
    let meta = s.browser_tab_meta(bid)?;
    let title = pane.browser_label_for_tab(meta, cx);
    let address = pane.address_of_tab(meta, cx);
    let hover = &mut pane.browser_hover;
    let thumb = hover.thumbnails.get(&bid).map(|(_, image)| image.clone());
    let preview_cell = hover.preview_bounds.entry(bid).or_default().clone();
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
                    words(12.0, p.text_primary, title)
                        .font_semibold()
                        .truncate(),
                )
                .children(address.map(|address| words(11.0, p.text_muted, address).truncate())),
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
