//! Browser tab-strip button helpers (audio mute, pin/unpin with tooltips — `T2`, `T6`).

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

use super::AgentRightPane;

fn tab_mini_icon_btn(
    id: impl Into<SharedString>,
    dbg: Option<String>,
    tip: &'static str,
    hover_reveal: Option<SharedString>,
    icon: Icon,
    p: &SagePalette,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .when_some(dbg, |d, sel| d.debug_selector(move || sel.clone()))
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when_some(hover_reveal, |d, group| {
            d.invisible().group_hover(group, |s| s.visible())
        })
        .hover(|h| h.bg(p.fill_soft))
        .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx);
        })
        .child(icon)
}

pub(super) fn tab_close_btn(
    id: String,
    dbg: Option<String>,
    always_visible: bool,
    group_name: SharedString,
    p: &SagePalette,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> impl gpui::IntoElement {
    tab_mini_icon_btn(
        id,
        dbg,
        "Close tab",
        (!always_visible).then_some(group_name),
        Icon::new(gpui_component::IconName::Close)
            .size(px(10.0))
            .text_color(p.text_muted),
        p,
        on_click,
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
    let icon = Icon::new(if muted {
        AssetIcon::VolumeX
    } else {
        AssetIcon::Volume2
    })
    .size(px(11.0))
    .text_color(if muted { p.text_muted } else { p.accent });
    tab_mini_icon_btn(
        dbg_audio.clone(),
        Some(dbg_audio),
        if muted { "Unmute tab" } else { "Mute tab" },
        None,
        icon,
        p,
        move |cx| ent_mute.update(cx, |pane, cx| pane.toggle_browser_tab_mute(bid, cx)),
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
    let icon = Icon::new(if is_pinned {
        AssetIcon::PinOff
    } else {
        AssetIcon::Pin
    })
    .size(px(10.5))
    .text_color(if is_pinned { p.accent } else { p.text_muted });
    tab_mini_icon_btn(
        pin_id.clone(),
        Some(pin_id),
        if is_pinned {
            "Unpin web app"
        } else {
            "Pin web app"
        },
        (!is_pinned).then_some(group_name),
        icon,
        p,
        move |cx| {
            let u = pin_url.clone();
            ent_pin.update(cx, |pane, cx| pane.toggle_browser_tab_pin(bid, u, cx));
        },
    )
    .into_any_element()
}
