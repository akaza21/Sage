//! Shared canonical `BackButton` component (`F1` icon & polish requirement).
//!
//! Uses Sage's Settings `"Back to app"` visual spec as the single source of truth across
//! Settings, Editor Back-to-chat, Return-to-origin-thread, and Onboarding:
//! `ChevronLeft` `14px` optically aligned on a `16px` midline with a `13px` medium truncating
//! label, `28px` height, `8px` horizontal padding, `6px` gap, `6px` radius, palette tokens only,
//! full-title tooltip, hover/active/disabled states, and keyboard focus ring + Enter/Space support.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};

use crate::theme::SagePalette;

pub const BACK_BUTTON_HEIGHT_PX: f32 = 28.0;
pub const BACK_BUTTON_ICON_PX: f32 = 14.0;
pub const BACK_BUTTON_TEXT_PX: f32 = 13.0;
pub const BACK_BUTTON_LINE_H_PX: f32 = 16.0;
pub const BACK_BUTTON_PAD_X_PX: f32 = 8.0;
pub const BACK_BUTTON_GAP_PX: f32 = 6.0;
pub const BACK_BUTTON_RADIUS_PX: f32 = 6.0;
pub const BACK_BUTTON_DEFAULT_MAX_W_PX: f32 = 180.0;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Canonical back-navigation control shared across all Sage surfaces (`F1`).
#[derive(IntoElement)]
pub struct BackButton {
    id: SharedString,
    icon: IconName,
    label: SharedString,
    tooltip: Option<SharedString>,
    max_width_px: f32,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    palette: SagePalette,
    on_click: Option<ClickHandler>,
}

impl BackButton {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        palette: SagePalette,
    ) -> Self {
        Self {
            id: id.into(),
            icon: IconName::ChevronLeft,
            label: label.into(),
            tooltip: None,
            max_width_px: BACK_BUTTON_DEFAULT_MAX_W_PX,
            disabled: false,
            focus_handle: None,
            palette,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = icon;
        self
    }

    pub fn tooltip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn max_w_px(mut self, max_w: f32) -> Self {
        self.max_width_px = max_w;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for BackButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        let disabled = self.disabled;
        let id = self.id;
        let selector = id.clone();
        let icon_sel = SharedString::from(format!("{id}-icon"));
        let label_sel = SharedString::from(format!("{id}-label"));
        let group = SharedString::from(format!("back-btn-grp-{id}"));
        let tip = self.tooltip.unwrap_or_else(|| self.label.clone());
        let fh = self.focus_handle.unwrap_or_else(|| {
            window
                .use_keyed_state(
                    SharedString::from(format!("back-btn-fh-{id}")),
                    cx,
                    |_, cx| cx.focus_handle(),
                )
                .read(cx)
                .clone()
        });
        let is_focused = !disabled && fh.is_focused(window);
        let icon_fg = if disabled { p.text_dim } else { p.text_muted };
        let label_fg = if disabled {
            p.text_dim
        } else {
            p.text_secondary
        };
        let text_primary = p.text_primary;
        let row_hover = p.row_hover;
        let row_selected = p.row_selected;
        let click_cb = self.on_click.clone();
        let key_cb = self.on_click;

        h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .group(group.clone())
            .flex_shrink_0()
            .h(px(BACK_BUTTON_HEIGHT_PX))
            .px(px(BACK_BUTTON_PAD_X_PX))
            .gap(px(BACK_BUTTON_GAP_PX))
            .items_center()
            .rounded(px(BACK_BUTTON_RADIUS_PX))
            .border_1()
            .border_color(if is_focused {
                p.accent
            } else {
                gpui::transparent_black()
            })
            .text_color(label_fg)
            .when(!disabled, |el| {
                el.track_focus(&fh)
                    .cursor_pointer()
                    .hover(move |s| s.bg(row_hover).text_color(text_primary))
                    .active(move |s| s.bg(row_selected).text_color(text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |ev, window, cx| {
                        cx.stop_propagation();
                        if let Some(cb) = &click_cb {
                            cb(ev, window, cx);
                        }
                    })
                    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                        let key = ev.keystroke.key.as_str();
                        let plain = !ev.keystroke.modifiers.control
                            && !ev.keystroke.modifiers.alt
                            && !ev.keystroke.modifiers.platform;
                        if plain && matches!(key, "enter" | "space") {
                            cx.stop_propagation();
                            if let Some(cb) = &key_cb {
                                cb(&ClickEvent::default(), window, cx);
                            }
                        }
                    })
            })
            .when(disabled, |el| el.cursor_default())
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .child(
                div()
                    .debug_selector(move || icon_sel.to_string())
                    .h(px(BACK_BUTTON_LINE_H_PX))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(icon_fg)
                    .when(!disabled, |d| {
                        d.group_hover(group, move |s| s.text_color(text_primary))
                    })
                    .child(Icon::new(self.icon).size(px(BACK_BUTTON_ICON_PX))),
            )
            .child(
                div()
                    .debug_selector(move || label_sel.to_string())
                    .max_w(px(self.max_width_px))
                    .truncate()
                    .text_size(px(BACK_BUTTON_TEXT_PX))
                    .line_height(px(BACK_BUTTON_LINE_H_PX))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.label),
            )
    }
}
