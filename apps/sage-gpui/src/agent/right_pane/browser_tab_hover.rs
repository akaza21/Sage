//! Inactive browser-tab hover preview card (`LL3`, `MM4`, `P2-1`, `P3-10`) and off-UI-thread
//! BGRA thumbnail capture/eviction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Image, ImageFormat, ImageId, ImageSource, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, RenderImage, Styled as _, StyledImage as _,
    SvgRenderer, Task, div, img, prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_component::{StyledExt as _, v_flex};

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverPlacement, anchor_from_button_bounds, bounds_tracker,
    clamp_popover_rect,
};
use crate::state::RightPaneLens;
use crate::theme::SagePalette;

use super::AgentRightPane;

const THUMB_MAX_W: u32 = 440;
const THUMB_MAX_H: u32 = 248;

/// Groups all inactive-tab hover preview and async thumbnail state owned by `AgentRightPane`.
pub(super) struct BrowserHoverState {
    pub thumbnails: HashMap<u64, (ImageId, Arc<RenderImage>)>,
    pub thumb_tasks: HashMap<u64, Task<()>>,
    pub tab_bounds: HashMap<u64, BoundsCell>,
    pub preview_bounds: BoundsCell,
    pub last_active_tab: Option<u64>,
    pub hover_task: Option<(u64, Task<()>)>,
    pub hovered_tab: Option<u64>,
}

impl Default for BrowserHoverState {
    fn default() -> Self {
        Self {
            thumbnails: HashMap::new(),
            thumb_tasks: HashMap::new(),
            tab_bounds: HashMap::new(),
            preview_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            last_active_tab: None,
            hover_task: None,
            hovered_tab: None,
        }
    }
}

impl BrowserHoverState {
    pub(super) fn drop_all_thumbnails(&mut self, cx: &mut App) {
        for (_, (_, image)) in self.thumbnails.drain() {
            crate::editor::image_tab::drop_render_image(image, cx);
        }
    }
}

/// Packs raw top-down 32-bit BGRA pixels into a 54-byte uncompressed BMP buffer (zero PNG/zlib
/// roundtrip — `P2-1`) and builds a GPU `RenderImage`.
fn bgra_to_render_image(
    width: u32,
    height: u32,
    bgra: &[u8],
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let file_size = 54u32.checked_add(pixel_bytes)?;
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&width.to_le_bytes());
    bmp.extend_from_slice(&(-(height as i32)).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&32u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 16]);
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(svg)
        .ok()
}

fn downsample_frame_to_thumbnail(
    src: &Arc<RenderImage>,
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let sz = src.size(0);
    let (sw, sh) = (u32::from(sz.width), u32::from(sz.height));
    if sw == 0 || sh == 0 {
        return None;
    }
    let bytes = src.as_bytes(0)?;
    if bytes.len() != (sw as usize).checked_mul(sh as usize)?.checked_mul(4)? {
        return None;
    }
    let scale = (THUMB_MAX_W as f64 / sw as f64)
        .min(THUMB_MAX_H as f64 / sh as f64)
        .min(1.0);
    let tw = ((sw as f64 * scale).round() as u32).clamp(1, THUMB_MAX_W);
    let th = ((sh as f64 * scale).round() as u32).clamp(1, THUMB_MAX_H);
    let scaled = crate::browser::downsample_bgra(bytes, sw, sh, tw, th);
    bgra_to_render_image(tw, th, &scaled, svg)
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
            self.browser_hover
                .tab_bounds
                .entry(id)
                .or_insert_with(|| std::rc::Rc::new(std::cell::Cell::new(None)));
        }
        self.browser_hover
            .tab_bounds
            .retain(|id, _| open_ids.contains(id));
        self.browser_hover
            .thumb_tasks
            .retain(|id, _| open_ids.contains(id));
        let closed: Vec<u64> = self
            .browser_hover
            .thumbnails
            .keys()
            .copied()
            .filter(|id| !open_ids.contains(id))
            .collect();
        for id in closed {
            if let Some((_, old)) = self.browser_hover.thumbnails.remove(&id) {
                crate::editor::image_tab::drop_render_image(old, cx);
            }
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
                .spawn(async move { downsample_frame_to_thumbnail(&frame_img, svg) })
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
            .and_then(|u| url::Url::parse(&u).ok())
            .and_then(|p| {
                let h = p.host_str()?;
                Some(
                    p.port()
                        .map_or_else(|| h.to_owned(), |port| format!("{h}:{port}")),
                )
            })
            .unwrap_or_else(|| "Browser".to_owned())
    }
}

/// Renders the ChatGPT-style dark rounded hover preview card anchored directly under the hovered
/// inactive browser tab (`LL3`/`P3-11`/`MM4`/`P3-10`, ref `16-tab-hover-preview.png`).
/// Does not register in `PopoverDismissRegistry` so Escape in composer/address bar is never stolen.
pub(super) fn render_browser_tab_hover_preview(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> Option<AnyElement> {
    if pane.open_popover.is_some() || pane.file_context_menu.is_some() {
        return None;
    }
    let bid = pane.browser_hover.hovered_tab?;
    let s = pane.state.read(cx);
    if s.right_pane_lens == RightPaneLens::Browser(bid) {
        return None;
    }
    if let RightPaneLens::Browser(active_id) = s.right_pane_lens
        && pane
            .browsers
            .get(&active_id)
            .is_some_and(|b| b.read(cx).has_open_popover())
    {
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
    let (card_bg, title_fg, host_fg, border_fg) = if p.is_dark {
        (
            rgb(0x202022).into(),
            rgb(0xf4f4f5).into(),
            rgb(0xa1a1aa).into(),
            rgba(0xffffff1f).into(),
        )
    } else {
        (p.popover, p.text_primary, p.text_muted, p.hairline_strong)
    };
    let card_h = pane
        .browser_hover
        .preview_bounds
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
        .bg(card_bg)
        .border_1()
        .border_color(border_fg)
        .shadow_md()
        .child(bounds_tracker(pane.browser_hover.preview_bounds.clone()))
        .child(
            v_flex()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_semibold()
                        .text_color(title_fg)
                        .truncate()
                        .child(title),
                )
                .when_some(host, |col, h| {
                    col.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(host_fg)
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
        let (anchor, center) = match pane
            .browser_hover
            .tab_bounds
            .get(&bid)
            .filter(|cell| cell.get().is_some())
        {
            Some(cell) => (
                anchor_from_button_bounds(cell, gpui::point(px(rx + 12.0), px(ry + 22.0))),
                true,
            ),
            None => (
                PopoverAnchor::Button {
                    left: rx + 12.0,
                    top: ry + 8.0,
                    right: rx + 120.0,
                    bottom: ry + 36.0,
                },
                false,
            ),
        };
        let pos = clamp_popover_rect(PopoverPlacement {
            anchor,
            width: 236.0,
            height: card_h,
            viewport_w: rx + f32::from(root.size.width),
            viewport_h: ry + f32::from(root.size.height),
            container_origin: (rx, ry),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: center,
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
