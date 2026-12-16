//! Browser tab-strip button helpers (audio mute, pin/unpin with tooltips — `T2`, `T6`)
//! and inactive-tab hover preview card (`T5b`, ref `16-tab-hover-preview.png`).

use gpui::{
    AnyElement, Context, Entity, ImageSource, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _, StyledExt as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::RightPaneLens;
use crate::theme::SagePalette;

use super::AgentRightPane;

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

/// Renders the ChatGPT-style dark rounded hover preview card for an inactive browser tab
/// (`T5b`, ref `16-tab-hover-preview.png`): bold title, muted host, and small live thumbnail.
pub(super) fn render_browser_tab_hover_preview(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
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
        .browsers
        .get(&bid)
        .and_then(|b| b.read(cx).preview_thumbnail());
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
    Some(
        gpui::deferred(div().absolute().top(px(42.0)).left(px(12.0)).child(card))
            .with_priority(3)
            .into_any_element(),
    )
}
