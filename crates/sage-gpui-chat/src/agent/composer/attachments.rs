//! Rows of attached files, pictures and context above the message box.

use std::sync::Arc;

use gpui::{
    App, ClickEvent, Context, Div, Entity, ImageSource, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement, StatefulInteractiveElement as _, Styled, StyledImage as _, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::state::{
    ComposerAttachment, ComposerContextChip, LightboxImageItem, WorkbenchState,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{Named as _, ghost_icon_button, tinted_icon, words};

fn format_byte_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 511) / 1024)
    } else {
        format!("{bytes} B")
    }
}

fn thumbnail(source: ImageSource, radius: f32, palette: &SagePalette) -> Div {
    div()
        .size(px(24.0))
        .rounded(px(radius))
        .overflow_hidden()
        .border_1()
        .border_color(palette.hairline)
        .child(img(source).size(px(24.0)).object_fit(ObjectFit::Cover))
}

pub(super) fn render_attachments_row(
    items: &[ComposerAttachment],
    chat_key: &str,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let chips = items.iter().map(|att| {
        let size = (att.byte_len > 0).then(|| format_byte_size(att.byte_len));
        let (pad, lead) = if let Some(image) = att.image_preview.clone() {
            let caption = std::iter::once("Attached image")
                .chain(size.as_deref())
                .collect::<Vec<_>>()
                .join(" · ");
            let shown = LightboxImageItem {
                label: att.label.clone(),
                caption,
                data_url: None,
                resource: None,
                decoded: Some(image.clone()),
                render_image: None,
                diagram_source: None,
                diagram_extras: None,
            };
            let state = state.clone();
            let lead = thumbnail(ImageSource::Image(image), 5.0, palette)
                .named(format!("att-img-{slot_tag}-{}", att.id))
                .flex_shrink_0()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| s.open_lightbox(vec![shown.clone()], 0, cx));
                });
            (6.0, lead.into_any_element())
        } else {
            let icon = if att.kind == "code" {
                IconName::FileText
            } else {
                IconName::File
            };
            let icon = tinted_icon(icon, 14.0, palette.text_secondary);
            (10.0, icon.into_any_element())
        };
        let (state, key, id) = (state.clone(), chat_key.to_owned(), att.id.clone());
        h_flex()
            .h(px(36.0))
            .pl(px(pad))
            .pr(px(6.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(10.0))
            .bg(palette.row_selected)
            .border_1()
            .border_color(palette.hairline_strong)
            .child(lead)
            .child(
                words(12.0, palette.text_body, att.label.clone())
                    .max_w(px(140.0))
                    .truncate(),
            )
            .children(size.map(|size| words(10.5, palette.text_dim, size).flex_shrink_0()))
            .child(
                ghost_icon_button(
                    format!("rm-att-{slot_tag}-{}", att.id),
                    IconName::Close,
                    "Remove attachment",
                )
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| s.remove_attachment(&key, &id, cx));
                }),
            )
    });
    h_flex()
        .flex_wrap()
        .gap(px(8.0))
        .px(px(12.0))
        .pt(px(12.0))
        .children(chips)
}

pub(super) fn render_chips_row(
    chips: &[ComposerContextChip],
    chat_key: &str,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let shown = || (chips.iter()).filter(|c| c.citation.is_none() && !c.is_carried());
    let act =
        |chip: &ComposerContextChip,
         act: fn(&mut WorkbenchState, &str, &str, &mut Context<WorkbenchState>)| {
            let (state, key, id) = (state.clone(), chat_key.to_owned(), chip.id.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                state.update(cx, |s, cx| act(s, &key, &id, cx));
            }
        };
    let pills = shown().map(|chip| {
        let has_details = !chip.details.is_empty();
        let (icon, remove) = if has_details {
            (
                Icon::new(AssetIcon::MessageSquare),
                "Remove annotations attachment",
            )
        } else {
            (Icon::new(IconName::FileText), "Remove context")
        };
        h_flex()
            .named(format!("chip-{slot_tag}-{}", chip.id))
            .h(px(26.0))
            .pl(px(9.0))
            .pr(px(4.0))
            .gap(px(5.0))
            .items_center()
            .rounded_full()
            .bg(palette.fill_soft)
            .when(has_details, |pill| {
                pill.cursor_pointer()
                    .hover(|pill| pill.bg(palette.row_hover))
                    .on_click(act(chip, WorkbenchState::toggle_context_chip_expanded))
            })
            .child(tinted_icon(icon, 12.0, palette.text_muted))
            .child(words(12.0, palette.text_body, chip.label.clone()))
            .child(
                ghost_icon_button(
                    format!("rm-chip-{slot_tag}-{}", chip.id),
                    IconName::Close,
                    remove,
                )
                .on_click(act(chip, WorkbenchState::remove_context_chip)),
            )
    });
    let opened = shown().filter(|chip| chip.expanded && !chip.details.is_empty());
    let details = opened.map(|chip| {
        let lines = chip.details.iter();
        let pictures = chip
            .thumbnails
            .iter()
            .take(8)
            .map(|picture| thumbnail(ImageSource::Render(Arc::clone(picture)), 4.0, palette));
        v_flex()
            .debug_selector(|| "composer-annotations-expanded".into())
            .px(px(10.0))
            .py(px(6.0))
            .gap(px(3.0))
            .rounded(px(8.0))
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline)
            .children(lines.map(|line| {
                words(11.5, palette.text_secondary, line.clone())
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
            }))
            .when(!chip.thumbnails.is_empty(), |details| {
                let row = h_flex().flex_wrap().gap(px(4.0)).pt(px(2.0));
                details.child(row.children(pictures))
            })
    });
    v_flex()
        .gap(px(6.0))
        .px(px(14.0))
        .pt(px(10.0))
        .child(h_flex().flex_wrap().gap(px(6.0)).children(pills))
        .children(details)
}
