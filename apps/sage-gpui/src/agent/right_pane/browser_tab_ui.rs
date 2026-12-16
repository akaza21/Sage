//! Browser tab-strip button helpers (audio mute, pin/unpin with tooltips — `T2`, `T6`)
//! and inactive-tab hover preview card (`T5b`, ref `16-tab-hover-preview.png`).

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, SvgRenderer, div, img,
    prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _, StyledExt as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{
    PopoverAnchor, PopoverPlacement, anchor_from_button_bounds, clamp_popover_rect,
    render_anchored_popover,
};
use crate::state::RightPaneLens;
use crate::theme::SagePalette;

use super::AgentRightPane;

const THUMB_MAX_W: u32 = 440;
const THUMB_MAX_H: u32 = 248;

fn downsample_render_image(src: &Arc<RenderImage>, svg: SvgRenderer) -> Option<Arc<RenderImage>> {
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
    let mut out = vec![0u8; (tw as usize) * (th as usize) * 4];
    for y in 0..th {
        let sy0 = ((u64::from(y) * u64::from(sh)) / u64::from(th)) as usize;
        let sy1 = (((u64::from(y + 1) * u64::from(sh)) / u64::from(th)) as usize)
            .max(sy0 + 1)
            .min(sh as usize);
        for x in 0..tw {
            let sx0 = ((u64::from(x) * u64::from(sw)) / u64::from(tw)) as usize;
            let sx1 = (((u64::from(x + 1) * u64::from(sw)) / u64::from(tw)) as usize)
                .max(sx0 + 1)
                .min(sw as usize);
            let (mut b, mut g, mut r, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for sy in sy0..sy1 {
                let row = sy * (sw as usize) * 4;
                for sx in sx0..sx1 {
                    let i = row + sx * 4;
                    b += u64::from(bytes[i]);
                    g += u64::from(bytes[i + 1]);
                    r += u64::from(bytes[i + 2]);
                    a += u64::from(bytes[i + 3]);
                    n += 1;
                }
            }
            let dst = ((y as usize) * (tw as usize) + (x as usize)) * 4;
            out[dst] = (b / n) as u8;
            out[dst + 1] = (g / n) as u8;
            out[dst + 2] = (r / n) as u8;
            out[dst + 3] = (a / n) as u8;
        }
    }
    let png = crate::mermaid::encode_bgra_png(tw, th, &out).ok()?;
    Image::from_bytes(ImageFormat::Png, png)
        .to_image_data(svg)
        .ok()
}

impl AgentRightPane {
    /// Captures one bounded scaled-down thumbnail per browser tab from its last painted frame,
    /// keeps tab-bounds cells for open tabs, and evicts GPU textures immediately on tab close (`LL3`).
    pub(super) fn sync_browser_tab_thumbnails(&mut self, cx: &mut Context<Self>) {
        let open_ids: HashSet<u64> = self
            .state
            .read(cx)
            .browser_tabs
            .iter()
            .map(|t| t.id)
            .collect();
        for &id in &open_ids {
            self.browser_tab_bounds
                .entry(id)
                .or_insert_with(|| std::rc::Rc::new(std::cell::Cell::new(None)));
        }
        self.browser_tab_bounds
            .retain(|id, _| open_ids.contains(id));
        let closed_ids: Vec<u64> = self
            .browser_thumbnails
            .keys()
            .copied()
            .filter(|id| !open_ids.contains(id))
            .collect();
        for id in closed_ids {
            if let Some((_, old)) = self.browser_thumbnails.remove(&id) {
                crate::editor::image_tab::drop_render_image(old, cx);
            }
        }
        let svg = cx.svg_renderer();
        for (&id, browser) in &self.browsers {
            if !open_ids.contains(&id) {
                continue;
            }
            let Some(frame_img) = browser.read(cx).preview_thumbnail() else {
                continue;
            };
            let ptr = Arc::as_ptr(&frame_img) as usize;
            if self
                .browser_thumbnails
                .get(&id)
                .is_some_and(|(prev_ptr, _)| *prev_ptr == ptr)
            {
                continue;
            }
            if let Some(scaled) = downsample_render_image(&frame_img, svg.clone())
                && let Some((_, old)) = self.browser_thumbnails.insert(id, (ptr, scaled))
            {
                crate::editor::image_tab::drop_render_image(old, cx);
            }
        }
    }
}

pub(super) fn tab_close_btn(
    id: String,
    dbg: Option<String>,
    always_visible: bool,
    group_name: SharedString,
    p: &SagePalette,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> impl gpui::IntoElement {
    div()
        .id(SharedString::from(id))
        .when_some(dbg, |d, sel| d.debug_selector(move || sel.clone()))
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!always_visible, |d| {
            d.invisible().group_hover(group_name, |s| s.visible())
        })
        .hover(|h| h.bg(p.fill_soft))
        .tooltip(|win, cx| Tooltip::new("Close tab").build(win, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx);
        })
        .child(
            Icon::new(gpui_component::IconName::Close)
                .size(px(10.0))
                .text_color(p.text_muted),
        )
}

pub(super) fn render_hidden_project_audio_btn(
    ids: Vec<u64>,
    ent_mute: Entity<AgentRightPane>,
    p: &SagePalette,
) -> AnyElement {
    Button::new("rp-hidden-project-audio")
        .debug_selector(|| "rp-hidden-project-audio".into())
        .ghost()
        .xsmall()
        .compact()
        .icon(AssetIcon::Volume2)
        .tooltip("Audio playing in another project — click to mute")
        .text_color(p.accent)
        .on_click(move |_, _, cx| {
            ent_mute.update(cx, |pane, cx| {
                for tid in &ids {
                    pane.toggle_browser_tab_mute(*tid, cx);
                }
            });
        })
        .into_any_element()
}

pub(super) fn render_browser_audio_btn(
    bid: u64,
    muted: bool,
    ent_mute: Entity<AgentRightPane>,
    p: &SagePalette,
) -> AnyElement {
    let dbg_audio = format!("rp-tab-browser-{bid}-audio");
    let tip = if muted { "Unmute tab" } else { "Mute tab" };
    div()
        .id(SharedString::from(dbg_audio.clone()))
        .debug_selector(move || dbg_audio.clone())
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|h| h.bg(p.fill_soft))
        .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            ent_mute.update(cx, |pane, cx| pane.toggle_browser_tab_mute(bid, cx));
        })
        .child(
            Icon::new(if muted {
                AssetIcon::VolumeX
            } else {
                AssetIcon::Volume2
            })
            .size(px(11.0))
            .text_color(if muted { p.text_muted } else { p.accent }),
        )
        .into_any_element()
}

pub(super) fn render_browser_tab_pin_btn(
    bid: u64,
    pin_url: String,
    is_pinned: bool,
    group_name: SharedString,
    ent_pin: Entity<AgentRightPane>,
    p: &SagePalette,
) -> AnyElement {
    let pin_id = format!("rp-tab-browser-{bid}-pin");
    let dbg_pin = pin_id.clone();
    let pin_tip = if is_pinned {
        "Unpin web app"
    } else {
        "Pin web app"
    };
    div()
        .id(SharedString::from(pin_id))
        .debug_selector(move || dbg_pin.clone())
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!is_pinned, |el| {
            el.invisible().group_hover(group_name, |s| s.visible())
        })
        .hover(|h| h.bg(p.fill_soft))
        .tooltip(move |win, cx| Tooltip::new(pin_tip).build(win, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let u = pin_url.clone();
            ent_pin.update(cx, |pane, cx| pane.toggle_browser_tab_pin(bid, u, cx));
        })
        .child(
            Icon::new(if is_pinned {
                AssetIcon::PinOff
            } else {
                AssetIcon::Pin
            })
            .size(px(10.5))
            .text_color(if is_pinned { p.accent } else { p.text_muted }),
        )
        .into_any_element()
}

/// Renders the ChatGPT-style dark rounded hover preview card anchored directly under the hovered
/// inactive browser tab (`LL3`/`P3-11`, ref `16-tab-hover-preview.png`) with Escape/outside-click dismiss.
pub(super) fn render_browser_tab_hover_preview(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> Option<AnyElement> {
    let bid = pane.hovered_browser_tab?;
    let s = pane.state.read(cx);
    if s.right_pane_lens == RightPaneLens::Browser(bid) {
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
        .browser_thumbnails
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
    let card_h = if thumb.is_some() { 184.0 } else { 54.0 };
    let card = v_flex()
        .id("rp-browser-tab-hover-preview")
        .debug_selector(|| "rp-browser-tab-hover-preview".into())
        .w(px(236.0))
        .p(px(8.0))
        .gap(px(6.0))
        .rounded(px(10.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_fg)
        .shadow_md()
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
            .browser_tab_bounds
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
    let dismiss_ent = cx.entity();
    Some(render_anchored_popover(
        "rp-browser-tab-hover-host",
        div().absolute().top(px(top)).left(px(left)),
        card.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let was = this.hovered_browser_tab.take().is_some();
                this.browser_hover_task = None;
                if was {
                    cx.notify();
                }
                was
            })
        },
        cx,
    ))
}
