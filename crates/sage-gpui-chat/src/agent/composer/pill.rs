//! Composer input card matching our finalized ditto design:
//! - `18px` rounded card (`#222220` warm dark / `#ffffff` light) with calm `1px` rim
//! - Attachments & context chips (when present) + auto-growing `14px` textarea
//! - Harmonized bottom toolbar: `[+] (16px)` `[Harness (16px) + Model + Effort v]` `[Context ring (14px)]`
//!   spacer `[Mic (14px)]` `[Queue]` `[Send/Stop (16px in 28px circle)]`

use gpui::{
    Div, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_ui_model::HarnessMark;

use super::attachments::{render_attachments_row, render_chips_row};
use super::carried_summary::render_carried_rows;
use super::citation_chips::{CitationChipsRowProps, render_citation_chips_row};
use super::context_popover::render_context_ring;
use super::pill_props::PillProps;
use super::pill_tail::{render_composer_pill_tail, round_tool};
use super::popover_router::opens;
use super::voice_bar::{render_voice_dictation_footer, render_voice_transcript_area};
use super::{ComposerPopover, ComposerView};
use crate::agent::artifact_surface::ArtifactDragPayload;
use crate::agent::{ChatSlot, brand_color};
use sage_gpui_core::loading::{SpinnerSize, render_spinner};
use sage_gpui_core::state::{ClipboardPastePayload, classify_clipboard_paste};
use sage_gpui_core::theme::{SagePalette, harness_mark_tinted, shows_context_usage, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, Labeled as _, Named as _, picks, tinted_icon, words};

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
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = props.view.slot.tag();
    let state = &props.view.state;
    let open = props.view.active_popover;
    let is_lit = !props.dictating && (props.view.focused || open.is_some());
    let has_citation_chips = props.chips.iter().any(|c| c.citation.is_some());
    let has_other_chips = (props.chips.iter()).any(|c| c.citation.is_none() && !c.is_carried());
    let load = props.workbench.carried_load();
    let load = load.filter(|_| props.view.slot == ChatSlot::NewThread);

    let drop_accent = palette.accent;
    let drop_composer = composer.clone();
    let drop_sel = format!("comp-pill-drop-{slot_tag}");
    v_flex()
        .id(SharedString::from(drop_sel.clone()))
        .debug_selector(move || drop_sel)
        .w_full()
        .rounded(px(18.0))
        .bg(palette.composer)
        .border_1()
        .border_color(if is_lit {
            let strength = if palette.is_dark { 0.16 } else { 0.28 };
            palette.text_primary.opacity(strength)
        } else {
            palette.hairline_strong
        })
        .drag_over::<ArtifactDragPayload>(move |style, _, _, _| {
            style.border_2().border_color(drop_accent)
        })
        .on_drop::<ArtifactDragPayload>(move |drag, window, cx| {
            drop_composer.update(cx, |c, cx| c.attach_artifact_drop(drag, window, cx));
        })
        .shadow_sm()
        .children(render_carried_rows(
            props.workbench,
            props.chat_key,
            props.chips,
            load,
            state,
            composer,
            palette,
        ))
        .when(has_citation_chips, |card| {
            card.child(render_citation_chips_row(
                &CitationChipsRowProps {
                    chips: props.chips,
                    chat_key: props.chat_key,
                    slot_tag,
                    narrow: props.narrow,
                    popover_open: open == Some(ComposerPopover::Citations),
                },
                state,
                composer,
                palette,
            ))
        })
        .when(!props.attachments.is_empty(), |card| {
            card.child(render_attachments_row(
                props.attachments,
                props.chat_key,
                slot_tag,
                state,
                palette,
            ))
        })
        .when(has_other_chips, |card| {
            card.child(render_chips_row(
                props.chips,
                props.chat_key,
                slot_tag,
                state,
                palette,
            ))
        })
        .map(|card| {
            if props.dictating {
                let metrics = props.workbench.voice_live_metrics();
                card.child(render_voice_transcript_area(props, &metrics, palette))
                    .child(render_voice_dictation_footer(
                        props, &metrics, composer, palette,
                    ))
            } else {
                card.child(render_text(&props.view.textarea, composer))
                    .child(render_tools(props, composer, palette))
            }
        })
}

fn render_text(textarea: &Entity<TextareaState>, composer: &Entity<ComposerView>) -> Div {
    let (text, pasted_into, composer) = (textarea.clone(), textarea.clone(), composer.clone());
    div()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(2.0))
        .min_h(px(50.0))
        .max_h(px(176.0))
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&text.focus_handle(cx), cx);
            cx.stop_propagation();
        })
        .child(
            Textarea::new(textarea)
                .appearance(false)
                .bordered(false)
                .small()
                .on_paste(
                    move |clipboard, window, cx| match classify_clipboard_paste(clipboard) {
                        ClipboardPastePayload::Image(image) => {
                            composer.update(cx, |c, cx| c.attach_clipboard_image(image, cx))
                        }
                        ClipboardPastePayload::Files(paths) => {
                            composer.update(cx, |c, cx| c.attach_clipboard_files(paths, cx))
                        }
                        ClipboardPastePayload::Text(text) => {
                            pasted_into.update(cx, |input, cx| input.replace(text, window, cx));
                            true
                        }
                        ClipboardPastePayload::Empty => false,
                    },
                ),
        )
}

fn render_tools(
    props: &PillProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> Div {
    let slot_tag = props.view.slot.tag();
    let hover = palette.row_hover;
    let is_open = |menu| props.view.active_popover == Some(menu);
    let fill = |menu| {
        if is_open(menu) {
            palette.row_selected
        } else {
            palette.row_hover.opacity(0.6)
        }
    };
    let brand = props.harness.and_then(|h| h.brand);
    let name = props.harness.map_or("Harness", |h| &h.name);
    let binding = (props.harness).map(|h| h.binding_id.as_deref().unwrap_or(&h.id));
    let effort = props.effort_label.as_deref().unwrap_or_default();
    let model = h_flex()
        .named(format!("comp-model-{slot_tag}"))
        .h(px(28.0))
        .min_w_0()
        .flex_shrink(1.0)
        .max_w(px(290.0))
        .px(px(9.0))
        .gap(px(6.0))
        .items_center()
        .rounded_full()
        .bg(fill(ComposerPopover::Model))
        .border_1()
        .border_color(if is_open(ComposerPopover::Model) {
            palette.hairline_strong
        } else {
            palette.hairline
        })
        .cursor_pointer()
        .hover(move |tool| tool.bg(hover))
        .button_stop(
            format!("Model: {name} {} {effort}", props.model_name),
            palette,
        )
        .on_click(opens(composer, ComposerPopover::Model))
        .child(harness_mark_tinted(
            &HarnessMark::from_harness(brand, name, binding),
            16.0,
            brand_color(brand, palette),
            palette,
        ))
        .child(
            words(12.5, palette.text_primary, props.model_name.clone())
                .min_w_0()
                .truncate()
                .font_medium(),
        )
        .children(
            (props.effort_label.clone())
                .filter(|_| !props.narrow)
                .map(|effort| words(12.0, palette.text_muted, effort).flex_shrink_0()),
        )
        .child(tinted_icon(IconName::ChevronDown, 11.0, palette.text_muted));
    let status = props.harness_status.clone().map(|status| {
        let checking = status == "Checking";
        h_flex()
            .h(px(22.0))
            .px(px(7.0))
            .gap(px(5.0))
            .items_center()
            .rounded_full()
            .bg(palette.row_selected)
            .text_size(ui_px(11.0))
            .text_color(palette.text_muted)
            .when(checking, |pill| {
                let id = SharedString::from(format!("comp-hstatus-spin-{slot_tag}"));
                pill.child(render_spinner(
                    id,
                    SpinnerSize::Xs,
                    palette.text_muted,
                    true,
                ))
            })
            .child(if checking {
                "Checking…".to_owned()
            } else {
                status
            })
    });
    let context = shows_context_usage().then(|| {
        let used = props.context_pct;
        let tip = used.map_or_else(
            || "Context window usage".to_owned(),
            |pct| format!("Context window usage ({pct}% used)"),
        );
        round_tool(format!("comp-ctx-{slot_tag}"))
            .w_auto()
            .min_w(px(26.0))
            .h(px(26.0))
            .flex_shrink(1.0)
            .when(is_open(ComposerPopover::Context), |tool| {
                tool.bg(palette.row_selected)
            })
            .hover(move |tool| tool.bg(hover))
            .labeled(tip)
            .keyboard_stop(palette)
            .on_click(opens(composer, ComposerPopover::Context))
            .child(render_context_ring(
                used.unwrap_or(0).min(100) as u8,
                *palette,
            ))
    });
    let plan = props.view.plan_mode.then(|| {
        h_flex()
            .named(format!("comp-plan-chip-{slot_tag}"))
            .h(px(24.0))
            .px(px(8.0))
            .gap(px(4.0))
            .rounded_full()
            .bg(palette.accent_surface)
            .border_1()
            .border_color(palette.accent.opacity(0.35))
            .items_center()
            .cursor_pointer()
            .button_stop("Turn off plan mode", palette)
            .on_click(picks(composer, ComposerView::toggle_plan_mode))
            .child(words(11.5, palette.accent_text, "Plan mode").font_medium())
            .child(tinted_icon(IconName::Close, 10.0, palette.accent_text))
    });

    h_flex()
        .h(px(44.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .child(
            round_tool(format!("comp-plus-{slot_tag}"))
                .flex_shrink(1.0)
                .bg(fill(ComposerPopover::Plus))
                .border_1()
                .border_color(palette.hairline)
                .hover(move |tool| tool.bg(hover))
                .labeled("Add to message")
                .keyboard_stop(palette)
                .on_click(opens(composer, ComposerPopover::Plus))
                .child(tinted_icon(IconName::Plus, 16.0, palette.text_secondary)),
        )
        .child(model)
        .children(status)
        .children(context)
        .children(plan)
        .child(div().flex_1())
        .child(render_composer_pill_tail(props, composer, palette))
}
