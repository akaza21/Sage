//! Pinned Web Apps strip with inline delete confirmation and "+ Pin App" form.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use sage_workbench_store::PinnedAppRecord;

use crate::theme::SagePalette;

use super::BrowserPane;

pub(super) fn render_pinned_strip(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    v_flex()
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py(px(6.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .flex_wrap()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(p.text_muted)
                                .child("Pinned Apps"),
                        )
                        .when(pane.pinned_apps.is_empty(), |el| {
                            el.child(div().text_xs().text_color(p.text_dim).child("None saved"))
                        })
                        .children(
                            pane.pinned_apps
                                .iter()
                                .enumerate()
                                .map(|(idx, app)| render_pinned_pill(pane, idx, app, p, cx)),
                        ),
                )
                .child(
                    div()
                        .id("browser-toggle-pin-form")
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.hairline)
                        .cursor_pointer()
                        .hover(|h| h.bg(p.row_hover))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_pin_form(window, cx);
                        }))
                        .child(
                            Icon::new(if pane.pin_form_open {
                                IconName::Close
                            } else {
                                IconName::Plus
                            })
                            .size(px(11.0))
                            .text_color(p.text_secondary),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child(if pane.pin_form_open { "Cancel" } else { "Pin" }),
                        ),
                ),
        )
        .when(pane.pin_form_open, |el| {
            el.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(p.subcard)
                    .border_t_1()
                    .border_color(p.hairline)
                    .child(
                        div()
                            .w(px(140.0))
                            .child(Input::new(&pane.pin_title_input).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&pane.pin_url_input).small()),
                    )
                    .child(
                        Button::new("browser-save-pin")
                            .label("Save")
                            .icon(IconName::Check)
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_pin_app(window, cx);
                            })),
                    ),
            )
        })
        .into_any_element()
}

fn render_pinned_pill(
    pane: &BrowserPane,
    idx: usize,
    app: &PinnedAppRecord,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let confirming = pane.confirm_delete_pin_id.as_deref() == Some(app.id.as_str());
    if confirming {
        let del_id = app.id.clone();
        return h_flex()
            .id(SharedString::from(format!("pinned-confirm-{idx}")))
            .items_center()
            .gap(px(5.0))
            .px(px(8.0))
            .py(px(2.0))
            .rounded_full()
            .bg(p.danger_surface)
            .border_1()
            .border_color(p.danger)
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(p.text_primary)
                    .child("Remove?"),
            )
            .child(
                div()
                    .id(SharedString::from(format!("pinned-confirm-yes-{idx}")))
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(p.danger)
                    .text_size(px(11.0))
                    .text_color(p.text_inverse)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete_pinned_app(del_id.clone(), cx);
                    }))
                    .child("Yes"),
            )
            .child(
                div()
                    .id(SharedString::from(format!("pinned-confirm-no-{idx}")))
                    .px(px(4.0))
                    .text_size(px(11.0))
                    .text_color(p.text_body)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete_pin_id = None;
                        cx.notify();
                    }))
                    .child("No"),
            )
            .into_any_element();
    }

    let url = app.url.clone();
    let ask_id = app.id.clone();
    let active = pane.current_url.as_deref() == Some(app.url.as_str());
    let monogram = app
        .icon_value
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            app.title
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "A".to_owned())
        });

    h_flex()
        .id(SharedString::from(format!("pinned-app-{idx}")))
        .items_center()
        .gap(px(5.0))
        .pl(px(6.0))
        .pr(px(5.0))
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .when(active, |el| {
            el.bg(p.accent_surface)
                .border_color(p.accent)
                .text_color(p.accent_text)
        })
        .when(!active, |el| {
            el.bg(p.composer)
                .border_color(p.hairline)
                .text_color(p.text_secondary)
                .hover(|s| s.bg(p.row_hover))
        })
        .child(
            h_flex()
                .id(SharedString::from(format!("pinned-open-{idx}")))
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.load_url(url.clone(), window, cx);
                }))
                .child(
                    div()
                        .size(px(15.0))
                        .rounded_full()
                        .bg(p.row_selected)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_semibold()
                        .text_color(p.text_primary)
                        .child(monogram),
                )
                .child(div().text_xs().child(app.title.clone())),
        )
        .child(
            div()
                .id(SharedString::from(format!("pinned-del-{idx}")))
                .size(px(15.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|h| h.bg(p.row_selected))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_delete_pin_id = Some(ask_id.clone());
                    cx.notify();
                }))
                .child(
                    Icon::new(IconName::Close)
                        .size(px(10.0))
                        .text_color(p.text_muted),
                ),
        )
        .into_any_element()
}
