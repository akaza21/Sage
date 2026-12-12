//! Pill composer surface and under-row layout (`C02`, `C15`–`C18`).

use gpui::{
    Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;

use super::attachments::{render_attachments_row, render_chips_row};
use super::{ComposerPopover, ComposerView};
use crate::state::{ActiveOverlay, ComposerAttachment, ComposerContextChip, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct PillProps<'a> {
    pub slot_tag: &'a str,
    pub chat_key: &'a str,
    pub active_popover: Option<ComposerPopover>,
    pub focused: bool,
    pub plan_mode: bool,
    pub active_turn: bool,
    pub has_content: bool,
    pub send_ok: bool,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub model_label: String,
    pub context_pct: Option<u32>,
    pub attachments: &'a [ComposerAttachment],
    pub chips: &'a [ComposerContextChip],
}

pub(super) fn render_composer_pill(
    props: &PillProps<'_>,
    textarea: &Entity<TextareaState>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = props.slot_tag;
    let hover = palette.row_hover;
    let (plus_c, model_c, ctx_c) = (composer.clone(), composer.clone(), composer.clone());
    let (send_c, stop_c, mic_st) = (composer.clone(), composer.clone(), state.clone());
    let send_ok = props.send_ok;
    let border_for = |target: ComposerPopover| {
        if props.active_popover == Some(target) {
            palette.accent
        } else {
            palette.hairline_strong
        }
    };
    let circle = |id: String, border: Hsla| {
        h_flex()
            .id(SharedString::from(id))
            .size(px(34.0))
            .rounded_full()
            .bg(palette.fill_soft)
            .border_1()
            .border_color(border)
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
    };
    let ctx_pct = props.context_pct;
    let pill_border = if props.focused || props.active_popover.is_some() {
        if palette.is_dark {
            hsla(0.0, 0.0, 1.0, 0.20)
        } else {
            palette.accent
        }
    } else {
        palette.hairline_strong
    };

    v_flex()
        .w_full()
        .rounded(px(24.0))
        .bg(palette.composer)
        .border_1()
        .border_color(pill_border)
        .shadow_md()
        .when(!props.attachments.is_empty(), |d| {
            d.child(render_attachments_row(
                props.attachments,
                props.chat_key,
                slot_tag,
                state,
                palette,
            ))
        })
        .when(!props.chips.is_empty(), |d| {
            d.child(render_chips_row(
                props.chips,
                props.chat_key,
                slot_tag,
                state,
                palette,
            ))
        })
        .child(
            div()
                .px(px(16.0))
                .pt(px(10.0))
                .pb(px(2.0))
                .max_h(px(132.0))
                .overflow_hidden()
                .child(
                    Textarea::new(textarea)
                        .appearance(false)
                        .bordered(false)
                        .small(),
                ),
        )
        .child(
            h_flex()
                .h(px(48.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(
                    circle(
                        format!("comp-plus-{slot_tag}"),
                        border_for(ComposerPopover::Plus),
                    )
                    .on_click(move |_, _, cx| {
                        plus_c.update(cx, |c, cx| c.toggle_popover(ComposerPopover::Plus, cx));
                    })
                    .child(
                        Icon::new(IconName::Plus)
                            .size(px(15.0))
                            .text_color(palette.text_primary),
                    ),
                )
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-model-{slot_tag}")))
                        .h(px(32.0))
                        .px(px(12.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded_full()
                        .bg(palette.fill_soft)
                        .border_1()
                        .border_color(border_for(ComposerPopover::Model))
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, _, cx| {
                            model_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Model, cx);
                            });
                        })
                        .child(harness_brand_icon(
                            props.harness_brand,
                            14.0,
                            props.harness_dot,
                        ))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(palette.text_primary)
                                .child(props.model_label.clone()),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(10.0))
                                .text_color(palette.text_muted),
                        ),
                )
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-ctx-{slot_tag}")))
                        .size(px(34.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if props.active_popover == Some(ComposerPopover::Context) {
                            palette.accent
                        } else {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        })
                        .when(
                            props.active_popover == Some(ComposerPopover::Context),
                            |d| d.bg(palette.fill_soft),
                        )
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, _, cx| {
                            ctx_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Context, cx);
                            });
                        })
                        .child(match ctx_pct {
                            Some(p) => div()
                                .size(px(20.0))
                                .rounded_full()
                                .border_2()
                                .border_color(if p >= 80 {
                                    palette.warning
                                } else {
                                    palette.text_secondary
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.5))
                                .text_color(palette.text_secondary)
                                .child(format!("{p}"))
                                .into_any_element(),
                            None => Icon::new(AssetIcon::Gauge)
                                .size(px(15.0))
                                .text_color(palette.text_muted)
                                .into_any_element(),
                        }),
                )
                .when(props.plan_mode, |d| {
                    d.child(
                        div()
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded_full()
                            .bg(palette.accent_surface)
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .text_color(palette.accent_text)
                            .child("Plan"),
                    )
                })
                .child(div().flex_1())
                .child(
                    circle(format!("comp-mic-{slot_tag}"), palette.hairline_strong)
                        .on_click(move |_, _, cx| {
                            mic_st.update(cx, |st, cx| {
                                st.overlay = Some(ActiveOverlay::SettingsModal);
                                cx.notify();
                            });
                        })
                        .child(
                            Icon::new(AssetIcon::Mic)
                                .size(px(15.0))
                                .text_color(palette.text_body),
                        ),
                )
                .when(!props.active_turn || props.has_content, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-send-{slot_tag}")))
                            .size(px(34.0))
                            .rounded_full()
                            .bg(if send_ok {
                                palette.text_primary
                            } else {
                                palette.row_selected
                            })
                            .items_center()
                            .justify_center()
                            .when(send_ok, |b| b.cursor_pointer())
                            .on_click(move |_, win, cx| {
                                if send_ok {
                                    send_c.update(cx, |c, cx| c.send_or_queue(win, cx));
                                }
                            })
                            .child(Icon::new(IconName::ArrowUp).size(px(15.0)).text_color(
                                if send_ok {
                                    palette.text_inverse
                                } else {
                                    palette.text_dim
                                },
                            )),
                    )
                })
                .when(props.active_turn, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-stop-{slot_tag}")))
                            .size(px(34.0))
                            .rounded_full()
                            .bg(palette.text_primary)
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                stop_c.update(cx, |c, cx| c.cancel_active_turn(cx));
                            })
                            .child(
                                Icon::new(IconName::Square)
                                    .size(px(11.0))
                                    .text_color(palette.text_inverse),
                            ),
                    )
                }),
        )
}
