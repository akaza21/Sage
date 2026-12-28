//! Linear-style controls shared by Settings, the Agent right pane, the Editor, and viewers.

use gpui::{
    AnimationExt as _, AnyElement, App, BoxShadow, ClickEvent, Div, FocusHandle, Font, Hsla,
    InteractiveElement, IntoElement, ParentElement, Role, SharedString, SpringAnimation, Stateful,
    StatefulInteractiveElement, Styled, TextRun, Toggled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::can_disable::{CanDisable, ReadAsDisabled as _};
use super::keyboard_stop::{KeyboardStop as _, Named as _};
use super::motion::SETTLE;
use crate::theme::{SagePalette, ui_px};

/// Understated Linear-style toggle switch (`32x18`).
pub fn switch_control(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let selector = id.clone();
    switch_track(id, on, palette)
        .debug_selector(move || selector.to_string())
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(Toggled::from(on))
        .keyboard_stop(&palette)
        .focus_visible(move |style| {
            style.shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), palette.text_primary).spread_radius(px(2.0)),
            ])
        })
        .cursor_pointer()
        .on_click(on_click)
}

pub fn switch_track(id: impl Into<SharedString>, on: bool, palette: SagePalette) -> Stateful<Div> {
    let id = id.into();
    let (selector, knob_selector) = (id.to_string(), format!("{id}-knob"));
    div()
        .id(id)
        .debug_selector(move || selector)
        .w(px(32.0))
        .h(px(18.0))
        .flex_shrink_0()
        .rounded_full()
        .p(px(2.5))
        .bg(if on {
            palette.accent
        } else {
            palette.hairline_strong
        })
        .child(
            div()
                .debug_selector(move || knob_selector)
                .relative()
                .size(px(13.0))
                .rounded_full()
                .bg(if on {
                    gpui::white()
                } else {
                    palette.text_secondary
                })
                .with_spring(
                    "knob",
                    SpringAnimation::new(SETTLE)
                        .to(px(if on { 14.0 } else { 0.0 }))
                        .with_epsilon(0.1),
                    |knob, left| knob.left(left),
                ),
        )
}

pub fn check_mark(on: bool, palette: SagePalette) -> Div {
    let tone = if on {
        palette.accent
    } else {
        palette.hairline_strong
    };
    div()
        .size(px(14.0))
        .flex_shrink_0()
        .rounded(px(3.0))
        .border_1()
        .border_color(tone)
        .when(on, |mark| {
            mark.bg(palette.accent)
                .child(tinted_icon(IconName::Check, 12.0, palette.text_inverse))
        })
}

/// Hairline track that groups `segment_pill`s.
pub fn segmented_bar(palette: SagePalette) -> Div {
    h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline)
}

/// `segment_pill` height / type scale.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SegmentSize {
    /// `25px` / `12px` (Settings, sidebar filters).
    Regular,
    /// `22px` / `11px` (toolbars, viewer headers).
    Compact,
}

/// One option of a segmented control; the label is also its accessible name.
pub fn segment_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    active: bool,
    size: SegmentSize,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    let selector = id.clone();
    let (h, pad, text) = match size {
        SegmentSize::Regular => (25.0, 9.0, 12.0),
        SegmentSize::Compact => (22.0, 7.0, 11.0),
    };
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .aria_label(label.clone())
        .keyboard_stop(&palette)
        .h(px(h))
        .max_w_full()
        .flex_shrink_0()
        .px(px(pad))
        .gap(px(5.0))
        .items_center()
        .rounded(px(5.0))
        .text_size(ui_px(text))
        .whitespace_nowrap()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.text_color(palette.text_muted)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(on_click)
        .when_some(icon, |el, icon_name| {
            el.child(Icon::new(icon_name).size(px(13.0)))
        })
        .child(div().min_w_0().truncate().child(label))
}

/// Calm neutral Linear pill button (`bg(row_selected)` + `hairline_strong` border).
pub fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: impl Into<Icon>,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> CanDisable {
    let color = if disabled {
        palette.text_disabled
    } else {
        palette.text_secondary
    };
    let icon = tinted_icon(icon, 13.0, color).into_any_element();
    marked_button(id.into(), label.into(), icon, disabled, palette, on_click)
}

/// The look of [`action_button`] with any mark before its label.
pub(crate) fn marked_button(
    id: SharedString,
    label: SharedString,
    mark: AnyElement,
    disabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> CanDisable {
    let fg = if disabled {
        palette.text_disabled
    } else {
        palette.text_primary
    };
    h_flex()
        .named(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(7.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(fg)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .keyboard_stop(&palette)
                .hover(move |s| s.bg(palette.fill_soft))
                .on_click(on_click)
        })
        .child(mark)
        .child(label)
        .read_as_disabled(disabled)
}

/// Compact rounded status chip.
pub fn status_badge(label: impl IntoElement, bg: Hsla, fg: Hsla) -> Div {
    words(11.0, fg, label)
        .px(px(7.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .font_medium()
        .whitespace_nowrap()
        .flex_shrink_0()
}

/// Unstyled `26px` inline pill row (icon + text) for row-level actions and states.
pub fn inline_pill() -> Div {
    h_flex()
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .text_size(ui_px(12.0))
}

/// Added and removed lines, such as `+12 −3`.
pub fn change_counts<N: std::fmt::Display>(added: N, removed: N, palette: &SagePalette) -> Div {
    let count = |text: String, color| div().text_color(color).child(text);
    h_flex()
        .gap(px(6.0))
        .text_size(ui_px(12.0))
        .child(count(format!("+{added}"), palette.success))
        .child(count(format!("−{removed}"), palette.danger))
}

pub fn words(size: f32, color: impl Into<Hsla>, text: impl IntoElement) -> Div {
    div()
        .text_size(ui_px(size))
        .text_color(color.into())
        .child(text)
}

/// `1px` full-width hairline.
pub fn divider(palette: SagePalette) -> Div {
    div().h(px(1.0)).w_full().bg(palette.hairline)
}

/// Page-level title (`22px` SemiBold) + `13px` muted subtitle with generous bottom rhythm.
pub fn section_header(title: &'static str, subtitle: &'static str, palette: SagePalette) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(5.0))
        .pb(px(4.0))
        .child(
            words(22.0, palette.text_primary, title)
                .line_height(ui_px(28.0))
                .font_semibold(),
        )
        .child(words(13.0, palette.text_muted, subtitle).line_height(ui_px(19.0)))
}

/// Leaves out the second click of a double click, which may land on a button that moved there.
pub fn first_click(
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if event.click_count() <= 1 {
            on_click(event, window, cx);
        } else {
            cx.stop_propagation();
        }
    }
}

pub fn confirm_buttons(
    id: &str,
    label: impl Into<SharedString>,
    palette: SagePalette,
    focus: Option<&FocusHandle>,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let ok = format!("{id}-ok");
    let ok_selector = ok.clone();
    h_flex()
        .justify_end()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.0))
        .child(
            text_button(id.to_owned(), "Cancel", &palette)
                .h(px(20.0))
                .px(px(4.0))
                .rounded(px(4.0))
                .text_size(ui_px(12.0))
                .font_normal()
                .bg(palette.fill_soft)
                .when_some(focus, |cancel, focus| cancel.track_focus(focus))
                .keyboard_stop(&palette)
                .on_click(first_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_cancel(window, cx);
                })),
        )
        .child(
            Button::new(SharedString::from(ok))
                .debug_selector(move || ok_selector.clone())
                .ghost()
                .xsmall()
                .bg(palette.danger_surface)
                .border_1()
                .border_color(palette.danger)
                .text_color(palette.text_primary)
                .label(label.into())
                .on_click(first_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_confirm(window, cx);
                })),
        )
}

pub fn text_button(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (hover, text) = (palette.row_selected, text.into());
    h_flex()
        .id(id.into())
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .role(Role::Button)
        .aria_label(text.clone())
        .font_medium()
        .text_color(palette.text_primary)
        .child(text)
}

pub fn outlined_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let hover = palette.fill_soft;
    let label = label.into();
    h_flex()
        .named(id)
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(13.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .bg(palette.row_selected)
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .button_stop(label.clone(), palette)
        .text_size(ui_px(13.0))
        .font_medium()
        .text_color(palette.text_primary)
        .child(label)
}

pub fn tinted_icon(icon: impl Into<Icon>, size: f32, color: impl Into<Hsla>) -> Icon {
    icon.into().size(px(size)).text_color(color.into())
}

/// The arrow of something that folds: down while open, right while closed.
pub fn fold_icon(open: bool) -> Icon {
    Icon::new(if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    })
}

const MAX_MEASURED_BYTES: usize = 400;

/// How wide one line of text is, or endless when it cannot be one short line.
pub(crate) fn line_width(text: &str, size: f32, font: &Font, window: &Window) -> f32 {
    if text.len() > MAX_MEASURED_BYTES || text.contains(['\n', '\r']) {
        return f32::INFINITY;
    }
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        ..TextRun::default()
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), ui_px(size), &[run], None);
    f32::from(line.width())
}
