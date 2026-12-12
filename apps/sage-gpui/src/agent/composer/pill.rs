//! Exact Composer dock card matching `ref_01_agent_home.png`:
//! - `16px` rounded `#15151a` (dark) / `#ffffff` (light) card with subtle `1px` rim
//! - Top location strip INSIDE card on new-chat drafts (`This computer` | project | branch)
//! - Textarea (`min_h: 58px`, `14px`)
//! - Bottom toolbar INSIDE card: ghost `+`, ghost `Harness + Model [· Effort]`, spacer,
//!   ghost Access mode pill with mode-specific icon, `16×16` circular context ring,
//!   ghost `Mic`, and `28×28` accent `Send` / danger `Stop` button.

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
use super::queued::render_location_strip;
use super::{ComposerPopover, ComposerView};
use crate::state::{ComposerAttachment, ComposerContextChip, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct PillProps<'a> {
    pub slot_tag: &'a str,
    pub chat_key: &'a str,
    pub is_draft: bool,
    pub project_name: &'a str,
    pub branch_name: Option<&'a str>,
    pub active_popover: Option<ComposerPopover>,
    pub focused: bool,
    pub plan_mode: bool,
    pub active_turn: bool,
    pub has_content: bool,
    pub send_ok: bool,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub model_label: String,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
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
    let (plus_c, model_c, ctx_c, acc_c) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
    );
    let (send_c, stop_c, mic_st) = (composer.clone(), composer.clone(), state.clone());
    let send_ok = props.send_ok;
    let active_turn = props.active_turn;
    let is_full_access = props.access_mode == SessionAccessMode::FullAccess;
    let acc_icon_color = if is_full_access {
        palette.warning
    } else {
        palette.text_muted
    };
    let acc_text_color = if is_full_access {
        palette.warning
    } else {
        palette.text_secondary
    };
    let ctx_pct = props.context_pct;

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
        .rounded(px(16.0))
        .bg(palette.composer)
        .border_1()
        .border_color(card_border)
        .shadow_md()
        .when(props.is_draft, |card| {
            card.child(render_location_strip(
                slot_tag,
                props.project_name,
                props.branch_name,
                state,
                palette,
            ))
        })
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
                .px(px(14.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .min_h(px(56.0))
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
                .h(px(38.0))
                .px(px(10.0))
                .pb(px(6.0))
                .gap(px(4.0))
                .items_center()
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-plus-{slot_tag}")))
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .when(ghost_active(ComposerPopover::Plus), |d| {
                            d.bg(palette.fill_soft)
                        })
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
                        .max_w(px(280.0))
                        .px(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded(px(8.0))
                        .when(ghost_active(ComposerPopover::Model), |d| {
                            d.bg(palette.fill_soft)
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
                            15.0,
                            props.harness_dot,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(props.model_label.clone()),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(11.0))
                                .text_color(palette.text_muted),
                        ),
                )
                .when(props.plan_mode, |d| {
                    d.child(
                        div()
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(palette.accent_surface)
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.accent_text)
                            .child("Plan"),
                    )
                })
                .child(div().flex_1())
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-access-{slot_tag}")))
                        .h(px(28.0))
                        .max_w(px(160.0))
                        .px(px(8.0))
                        .gap(px(5.0))
                        .items_center()
                        .rounded(px(8.0))
                        .when(ghost_active(ComposerPopover::Access), |d| {
                            d.bg(palette.fill_soft)
                        })
                        .when(active_turn, |b| b.opacity(0.45))
                        .when(!active_turn, |b| {
                            b.cursor_pointer().hover(move |s| s.bg(hover))
                        })
                        .on_click(move |_, win, cx| {
                            if !active_turn {
                                acc_c.update(cx, |c, cx| {
                                    c.toggle_popover(ComposerPopover::Access, win, cx);
                                });
                            }
                        })
                        .child(
                            Icon::new(access_mode_icon(props.access_mode))
                                .size(px(13.5))
                                .text_color(acc_icon_color),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(acc_text_color)
                                .child(props.access_label.to_owned()),
                        ),
                )
                .when(ctx_pct.is_some() || !props.is_draft, |row| {
                    row.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-ctx-{slot_tag}")))
                            .size(px(24.0))
                            .rounded_full()
                            .when(ghost_active(ComposerPopover::Context), |d| {
                                d.bg(palette.fill_soft)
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
                })
                .child(
                    h_flex()
                        .id(SharedString::from(format!("comp-mic-{slot_tag}")))
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, _, cx| {
                            mic_st.update(cx, |st, cx| st.open_settings(cx));
                        })
                        .child(
                            Icon::new(AssetIcon::Mic)
                                .size(px(15.0))
                                .text_color(palette.text_muted),
                        ),
                )
                .when(!active_turn || props.has_content, |d| {
                    d.child(
                        h_flex()
                            .id(SharedString::from(format!("comp-send-{slot_tag}")))
                            .size(px(28.0))
                            .rounded_full()
                            .bg(if send_ok {
                                palette.accent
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
                            .child(Icon::new(IconName::ArrowUp).size(px(15.0)).text_color(
                                if send_ok {
                                    palette.text_inverse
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
                            .bg(palette.danger)
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                stop_c.update(cx, |c, cx| c.cancel_active_turn(cx));
                            })
                            .child(
                                Icon::new(IconName::Square)
                                    .size(px(10.0))
                                    .text_color(palette.text_primary),
                            ),
                    )
                }),
        )
}

fn render_context_ring(pct: Option<u32>, palette: SagePalette) -> impl IntoElement {
    let ring_color = match pct {
        Some(p) if p >= 85 => palette.danger,
        Some(p) if p >= 60 => palette.warning,
        Some(p) if p > 0 => palette.accent,
        _ => palette.hairline_strong,
    };
    div()
        .size(px(16.0))
        .rounded_full()
        .border_2()
        .border_color(ring_color)
        .flex()
        .items_center()
        .justify_center()
        .when(pct.is_some_and(|p| p > 0), |ring| {
            ring.child(div().size(px(4.0)).rounded_full().bg(ring_color))
        })
}
