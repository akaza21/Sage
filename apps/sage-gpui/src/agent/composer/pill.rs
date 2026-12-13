//! Composer input card matching our finalized ditto design:
//! - `18px` rounded card (`#222220` warm dark / `#ffffff` light) with calm `1px` rim
//! - Attachments & context chips (when present) + auto-growing `14px` textarea
//! - Harmonized bottom toolbar: `[+] (16px)` `[Harness (16px) + Model + Effort v]` `[Context ring (14px)]`
//!   spacer `[Mic (14px)]` `[Queue]` `[Send/Stop (16px in 28px circle)]`

use gpui::{
    Entity, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessBrand;

use super::attachments::{render_attachments_row, render_chips_row};
use super::context_popover::render_context_ring;
use super::{ComposerPopover, ComposerView};
use crate::state::{ComposerAttachment, ComposerContextChip, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct PillProps<'a> {
    pub slot_tag: &'a str,
    pub chat_key: &'a str,
    pub narrow: bool,
    pub active_popover: Option<ComposerPopover>,
    pub focused: bool,
    pub plan_mode: bool,
    pub active_turn: bool,
    pub dictating: bool,
    pub has_content: bool,
    pub send_ok: bool,
    pub disabled_reason: Option<String>,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub model_name: String,
    pub effort_label: Option<String>,
    pub context_pct: Option<u32>,
    pub attachments: &'a [ComposerAttachment],
    pub chips: &'a [ComposerContextChip],
}

pub(super) fn access_mode_icon(mode: SessionAccessMode) -> AssetIcon {
    match mode {
        SessionAccessMode::ReadOnly => AssetIcon::Eye,
        SessionAccessMode::Ask => AssetIcon::Hand,
        SessionAccessMode::WorkspaceWrite | SessionAccessMode::AcceptEdits => AssetIcon::Pencil,
        SessionAccessMode::Plan => AssetIcon::Lightbulb,
        SessionAccessMode::Auto => AssetIcon::ShieldCheck,
        SessionAccessMode::FullAccess => AssetIcon::CircleAlert,
    }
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
    let pill_bg = palette.row_hover.opacity(0.6);
    let (plus_c, model_c, ctx_c, plan_c) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
    );
    let (send_c, queue_c, stop_c, mic_st, reason_st) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        state.clone(),
        state.clone(),
    );
    let mic_chat_key = props.chat_key.to_owned();
    let dictating = props.dictating;
    let send_ok = props.send_ok;
    let disabled_reason = props.disabled_reason.clone();
    let active_turn = props.active_turn;
    let ctx_pct = props.context_pct.unwrap_or(0).min(100) as u8;

    let card_border = if active_turn {
        palette.accent
    } else if props.focused || props.active_popover.is_some() {
        if palette.is_dark {
            hsla(0.0, 0.0, 1.0, 0.16)
        } else {
            palette.accent
        }
    } else {
        palette.hairline_strong
    };

    let ghost_active = |target: ComposerPopover| props.active_popover == Some(target);

    v_flex()
        .w_full()
        .rounded(px(18.0))
        .bg(palette.composer)
        .border_1()
        .border_color(card_border)
        .shadow_sm()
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
        .child({
            let ta_focus = textarea.clone();
            div()
                .px(px(12.0))
                .pt(px(10.0))
                .pb(px(2.0))
                .min_h(px(50.0))
                .max_h(px(176.0))
                .overflow_hidden()
                .cursor_text()
                .on_mouse_down(MouseButton::Left, move |_, win, cx| {
                    win.focus(&ta_focus.focus_handle(cx), cx);
                    cx.stop_propagation();
                })
                .child(
                    Textarea::new(textarea)
                        .appearance(false)
                        .bordered(false)
                        .small(),
                )
        })
        .child(
            h_flex()
                .h(px(44.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-plus-{slot_tag}")))
                        .size(px(28.0))
                        .rounded_full()
                        .bg(if ghost_active(ComposerPopover::Plus) {
                            palette.row_selected
                        } else {
                            pill_bg
                        })
                        .border_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, win, cx| {
                            plus_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Plus, win, cx);
                            });
                        })
                        .child(
                            Icon::new(IconName::Plus)
                                .size(px(16.0))
                                .text_color(palette.text_secondary),
                        ),
                )
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-model-{slot_tag}")))
                        .h(px(28.0))
                        .min_w_0()
                        .flex_shrink(1.0)
                        .max_w(px(290.0))
                        .px(px(9.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded_full()
                        .bg(if ghost_active(ComposerPopover::Model) {
                            palette.row_selected
                        } else {
                            pill_bg
                        })
                        .border_1()
                        .border_color(if ghost_active(ComposerPopover::Model) {
                            palette.hairline_strong
                        } else {
                            palette.hairline
                        })
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, win, cx| {
                            model_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Model, win, cx);
                            });
                        })
                        .child(harness_brand_icon(
                            props.harness_brand,
                            16.0,
                            props.harness_dot,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(props.model_name.clone()),
                        )
                        .when(!props.narrow, |row| {
                            row.when_some(props.effort_label.clone(), |row, eff| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.0))
                                        .text_color(palette.text_muted)
                                        .child(eff),
                                )
                            })
                        })
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(11.0))
                                .text_color(palette.text_muted),
                        ),
                )
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-ctx-{slot_tag}")))
                        .size(px(26.0))
                        .rounded_full()
                        .when(ghost_active(ComposerPopover::Context), |d| {
                            d.bg(palette.row_selected)
                        })
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, win, cx| {
                            ctx_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Context, win, cx);
                            });
                        })
                        .child(render_context_ring(ctx_pct, *palette)),
                )
                .when(props.plan_mode, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-plan-chip-{slot_tag}")))
                            .h(px(24.0))
                            .px(px(8.0))
                            .gap(px(4.0))
                            .rounded_full()
                            .bg(palette.accent_surface)
                            .border_1()
                            .border_color(palette.accent.opacity(0.35))
                            .items_center()
                            .cursor_pointer()
                            .on_click(move |_, win, cx| {
                                plan_c.update(cx, |c, cx| c.toggle_plan_mode(win, cx));
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.accent_text)
                                    .child("Plan mode"),
                            )
                            .child(
                                Icon::new(IconName::Close)
                                    .size(px(10.0))
                                    .text_color(palette.accent_text),
                            ),
                    )
                })
                .child(div().flex_1())
                .when(!props.narrow || !active_turn, |row| {
                    let mic_key = mic_chat_key.clone();
                    row.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-mic-{slot_tag}")))
                            .size(px(26.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .when(dictating, |d| {
                                d.bg(palette.danger_surface)
                                    .border_1()
                                    .border_color(palette.danger)
                            })
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .on_click(move |_, _, cx| {
                                mic_st.update(cx, |st, cx| {
                                    st.toggle_voice_dictation(mic_key.clone(), cx);
                                });
                            })
                            .child(Icon::new(AssetIcon::Mic).size(px(14.0)).text_color(
                                if dictating {
                                    palette.danger
                                } else {
                                    palette.text_muted
                                },
                            )),
                    )
                })
                .when(active_turn && props.has_content, |d| {
                    let reason_clone = disabled_reason.clone();
                    let r_st = reason_st.clone();
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-queue-{slot_tag}")))
                            .h(px(26.0))
                            .px(px(9.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(palette.row_selected)
                            .items_center()
                            .when(!send_ok, |b| b.opacity(0.45))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, win, cx| {
                                if send_ok {
                                    queue_c.update(cx, |c, cx| c.send_or_queue(win, cx));
                                } else if let Some(reason) = reason_clone.as_deref() {
                                    let msg = reason.to_owned();
                                    r_st.update(cx, |s, cx| {
                                        s.push_toast(msg, true);
                                        cx.notify();
                                    });
                                }
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .child("Queue"),
                            ),
                    )
                })
                .when(!active_turn, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-send-{slot_tag}")))
                            .size(px(28.0))
                            .rounded_full()
                            .bg(if send_ok {
                                palette.text_primary
                            } else {
                                palette.fill_soft
                            })
                            .items_center()
                            .justify_center()
                            .when(send_ok, |b| b.cursor_pointer())
                            .on_click(move |_, win, cx| {
                                if send_ok {
                                    send_c.update(cx, |c, cx| c.send_or_queue(win, cx));
                                }
                            })
                            .child(Icon::new(IconName::ArrowUp).size(px(16.0)).text_color(
                                if send_ok {
                                    palette.window
                                } else {
                                    palette.text_dim
                                },
                            )),
                    )
                })
                .when(active_turn, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-stop-{slot_tag}")))
                            .size(px(28.0))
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
                                    .text_color(palette.window),
                            ),
                    )
                }),
        )
}
