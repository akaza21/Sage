//! Composer input card matching our finalized ditto design:
//! - `18px` rounded card (`#222220` warm dark / `#ffffff` light) with calm `1px` rim
//! - Attachments & context chips (when present) + auto-growing `14px` textarea
//! - Harmonized bottom toolbar: `[+] (16px)` `[Harness (16px) + Model + Effort v]` `[Context ring (14px)]`
//!   spacer `[Mic (14px)]` `[Queue]` `[Send/Stop (16px in 28px circle)]`

use gpui::{
    Entity, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessBrand;

use super::attachments::{render_attachments_row, render_chips_row};
use super::carried_summary::render_carried_rows;
use super::citation_chips::{CitationChipsRowProps, render_citation_chips_row};
use super::context_popover::render_context_ring;
use super::pill_tail::{PillTailProps, render_composer_pill_tail};
use super::voice_bar::{
    VoiceBarProps, render_voice_dictation_footer, render_voice_transcript_area,
};
use super::{ComposerPopover, ComposerView};
use crate::state::{
    CarriedLoad, ClipboardPastePayload, ComposerAttachment, ComposerContextChip, VoiceLiveMetrics,
    WorkbenchState, classify_clipboard_paste,
};
use crate::theme::{SagePalette, harness_mark_tinted, shows_context_usage};
use crate::ui::Labeled as _;

pub(super) struct PillProps<'a> {
    pub slot_tag: &'a str,
    pub chat_key: &'a str,
    pub narrow: bool,
    pub active_popover: Option<ComposerPopover>,
    pub focused: bool,
    pub plan_mode: bool,
    pub active_turn: bool,
    pub dictating: bool,
    pub dictate_label: SharedString,
    pub voice_metrics: VoiceLiveMetrics,
    pub draft_text: &'a str,
    pub voice_partial_text: &'a str,
    pub voice_stable_partial_text: &'a str,
    pub voice_unstable_tail_text: &'a str,
    pub has_content: bool,
    pub send_ok: bool,
    pub disabled_reason: Option<String>,
    pub harness_status: Option<String>,
    pub harness_name: &'a str,
    pub harness_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub model_name: String,
    pub effort_label: Option<String>,
    pub context_pct: Option<u32>,
    pub attachments: &'a [ComposerAttachment],
    pub chips: &'a [ComposerContextChip],
    pub workbench: &'a WorkbenchState,
    pub carried_load: Option<&'a CarriedLoad>,
}

pub(super) fn access_mode_icon(mode: SessionAccessMode) -> AssetIcon {
    match mode {
        SessionAccessMode::ReadOnly => AssetIcon::Eye,
        SessionAccessMode::Ask => AssetIcon::Hand,
        SessionAccessMode::WorkspaceWrite | SessionAccessMode::AcceptEdits => AssetIcon::Pencil,
        SessionAccessMode::Plan => AssetIcon::Lightbulb,
        SessionAccessMode::Auto => AssetIcon::ShieldCheck,
        SessionAccessMode::FullAccess => AssetIcon::ShieldAlert,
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
    let (plus_c, model_c, ctx_c, plan_c, paste_c) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
    );
    let (dictating, active_turn) = (props.dictating, props.active_turn);
    let ctx_pct = props.context_pct.unwrap_or(0).min(100) as u8;
    let tail = render_composer_pill_tail(
        &PillTailProps {
            slot_tag,
            narrow: props.narrow,
            active_turn,
            has_content: props.has_content,
            send_ok: props.send_ok,
            disabled_reason: props.disabled_reason.clone(),
            dictate_label: props.dictate_label.clone(),
        },
        state,
        composer,
        palette,
    );

    let card_border = if dictating {
        palette.hairline_strong
    } else if props.focused || props.active_popover.is_some() {
        let strength = if palette.is_dark { 0.16 } else { 0.28 };
        palette.text_primary.opacity(strength)
    } else {
        palette.hairline_strong
    };

    let ghost_active = |target: ComposerPopover| props.active_popover == Some(target);

    let voice_body = dictating.then(|| {
        let bar_props = VoiceBarProps {
            slot_tag,
            metrics: props.voice_metrics.clone(),
            draft_text: props.draft_text,
            partial_text: props.voice_partial_text,
            stable_partial_text: props.voice_stable_partial_text,
            unstable_tail_text: props.voice_unstable_tail_text,
            has_content: props.has_content,
        };
        (
            render_voice_transcript_area(&bar_props, palette),
            render_voice_dictation_footer(&bar_props, composer, palette),
        )
    });

    let has_citation_chips = props.chips.iter().any(|c| c.citation.is_some());
    let has_other_chips = (props.chips.iter()).any(|c| c.citation.is_none() && !c.is_carried());

    v_flex()
        .w_full()
        .rounded(px(18.0))
        .bg(palette.composer)
        .border_1()
        .border_color(card_border)
        .shadow_sm()
        .children(render_carried_rows(
            props.workbench,
            props.chat_key,
            props.chips,
            props.carried_load,
            state,
            composer,
            palette,
        ))
        .when(has_citation_chips, |d| {
            d.child(render_citation_chips_row(
                &CitationChipsRowProps {
                    chips: props.chips,
                    chat_key: props.chat_key,
                    slot_tag,
                    narrow: props.narrow,
                    popover_open: ghost_active(ComposerPopover::Citations),
                },
                state,
                composer,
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
        .when(has_other_chips, |d| {
            d.child(render_chips_row(
                props.chips,
                props.chat_key,
                slot_tag,
                state,
                palette,
            ))
        })
        .when_some(voice_body, |d, (transcript, bar)| {
            d.child(transcript).child(bar)
        })
        .when(!dictating, |d| {
            let ta_focus = textarea.clone();
            d.child(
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
                            .small()
                            .on_paste(
                                move |clipboard, _window, cx| match classify_clipboard_paste(
                                    clipboard,
                                ) {
                                    ClipboardPastePayload::Image(img) => paste_c
                                        .update(cx, |c, cx| c.attach_clipboard_image(img, cx)),
                                    ClipboardPastePayload::Files(paths) => paste_c
                                        .update(cx, |c, cx| c.attach_clipboard_files(paths, cx)),
                                    ClipboardPastePayload::Text(_)
                                    | ClipboardPastePayload::Empty => false,
                                },
                            ),
                    ),
            )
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
                            .debug_selector(move || format!("comp-model-{slot_tag}"))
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
                            .child(harness_mark_tinted(
                                &sage_ui_model::HarnessMark::from_harness(
                                    props.harness_brand,
                                    props.harness_name,
                                    props.harness_id,
                                ),
                                16.0,
                                props.harness_dot,
                                palette,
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
                    .when_some(props.harness_status.clone(), |row, status| {
                        let checking = status == "Checking";
                        row.child(
                            h_flex()
                                .id(SharedString::from(format!("comp-hstatus-{slot_tag}")))
                                .h(px(22.0))
                                .px(px(7.0))
                                .gap(px(5.0))
                                .items_center()
                                .rounded_full()
                                .bg(palette.row_selected)
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .when(checking, |pill| {
                                    pill.child(crate::loading::render_spinner(
                                        SharedString::from(format!("comp-hstatus-spin-{slot_tag}")),
                                        crate::loading::SpinnerSize::Xs,
                                        palette.text_muted,
                                        true,
                                    ))
                                })
                                .child(if checking {
                                    "Checking…".to_owned()
                                } else {
                                    status
                                }),
                        )
                    })
                    .when(shows_context_usage(), |row| {
                        let ctx_tip: SharedString = match props.context_pct {
                            Some(pct) => format!("Context window usage ({pct}% used)").into(),
                            None => "Context window usage".into(),
                        };
                        row.child(
                            h_flex()
                                .id(SharedString::from(format!("comp-ctx-{slot_tag}")))
                                .debug_selector(move || format!("comp-ctx-{slot_tag}"))
                                .size(px(26.0))
                                .rounded_full()
                                .when(ghost_active(ComposerPopover::Context), |d| {
                                    d.bg(palette.row_selected)
                                })
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |d| d.bg(hover))
                                .labeled(ctx_tip)
                                .on_click(move |_, win, cx| {
                                    ctx_c.update(cx, |c, cx| {
                                        c.toggle_popover(ComposerPopover::Context, win, cx);
                                    });
                                })
                                .child(render_context_ring(ctx_pct, *palette)),
                        )
                    })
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
                    .child(tail),
            )
        })
}
