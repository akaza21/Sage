//! Main-thread attachment file picker (`cx.prompt_for_paths`), bounded reader, and chip rows.

use std::sync::Arc;

use gpui::{
    App, ClipboardEntry, Context, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _,
    IntoElement, Keystroke, ObjectFit, ParentElement, PathPromptOptions, SharedString,
    StatefulInteractiveElement as _, Styled, StyledImage as _, div, img, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::IMAGE_UPLOAD_BYTES;

use super::ComposerView;
use super::attachment_io::read_bounded_attachment;
use crate::state::{ComposerAttachment, ComposerContextChip, LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn prompt_and_load_attachment(
    state: Entity<WorkbenchState>,
    chat_key: String,
    attach_id: String,
    cx: &mut Context<ComposerView>,
) {
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Attach file".into()),
    });
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(paths))) = rx.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let loaded = cx
            .background_executor()
            .spawn(async move { read_bounded_attachment(attach_id, path) })
            .await;
        cx.update(|cx| {
            state.update(cx, |s, cx| match loaded {
                Ok(att) => {
                    s.push_attachment(&chat_key, att, cx);
                }
                Err(err) => {
                    s.push_toast(err, true);
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

pub(super) fn clipboard_image_on_paste(ks: &Keystroke, cx: &App) -> Option<Image> {
    let paste_chord = ks.key.eq_ignore_ascii_case("v")
        && !ks.modifiers.alt
        && !ks.modifiers.shift
        && if cfg!(target_os = "macos") {
            ks.modifiers.platform && !ks.modifiers.control
        } else {
            ks.modifiers.control && !ks.modifiers.platform
        };
    if !paste_chord {
        return None;
    }
    cx.read_from_clipboard()?
        .entries()
        .iter()
        .find_map(|e| match e {
            ClipboardEntry::Image(img) => Some(img.clone()),
            _ => None,
        })
}

pub(super) fn attachment_from_clipboard_image(
    attach_id: String,
    clip_img: &Image,
) -> Result<ComposerAttachment, String> {
    let bytes = clip_img.bytes();
    if bytes.is_empty() {
        return Err("Clipboard image is empty.".into());
    }
    let (format, media_type, ext, raw) = match clip_img.format() {
        ImageFormat::Png => {
            if bytes.len() > IMAGE_UPLOAD_BYTES {
                return Err(format!(
                    "Clipboard image exceeds the {} MB limit.",
                    IMAGE_UPLOAD_BYTES / (1024 * 1024)
                ));
            }
            (ImageFormat::Png, ImageMediaType::Png, "png", bytes.to_vec())
        }
        ImageFormat::Jpeg => {
            if bytes.len() > IMAGE_UPLOAD_BYTES {
                return Err(format!(
                    "Clipboard image exceeds the {} MB limit.",
                    IMAGE_UPLOAD_BYTES / (1024 * 1024)
                ));
            }
            (
                ImageFormat::Jpeg,
                ImageMediaType::Jpeg,
                "jpg",
                bytes.to_vec(),
            )
        }
        ImageFormat::Webp => {
            if bytes.len() > IMAGE_UPLOAD_BYTES {
                return Err(format!(
                    "Clipboard image exceeds the {} MB limit.",
                    IMAGE_UPLOAD_BYTES / (1024 * 1024)
                ));
            }
            (
                ImageFormat::Webp,
                ImageMediaType::Webp,
                "webp",
                bytes.to_vec(),
            )
        }
        ImageFormat::Bmp => {
            let png = sage_acp_service::transcode_clipboard_bmp_to_png(bytes)
                .map_err(|err| format!("Could not decode clipboard BMP image: {err}"))?;
            if png.is_empty() || png.len() > IMAGE_UPLOAD_BYTES {
                return Err(format!(
                    "Clipboard image exceeds the {} MB limit.",
                    IMAGE_UPLOAD_BYTES / (1024 * 1024)
                ));
            }
            (ImageFormat::Png, ImageMediaType::Png, "png", png)
        }
        other => {
            return Err(format!(
                "Unsupported clipboard image format ({other:?}). Copy as PNG, JPEG, WebP, or BMP."
            ));
        }
    };
    let preview = Arc::new(Image::from_bytes(format, raw.clone()));
    let byte_len = raw.len();
    Ok(ComposerAttachment {
        id: attach_id,
        label: format!("pasted-image.{ext}"),
        kind: "image".into(),
        content: String::new(),
        byte_len,
        image_media_type: Some(media_type),
        image_bytes: Some(raw),
        image_preview: Some(preview),
    })
}

fn format_byte_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 511) / 1024)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn render_attachments_row(
    items: &[ComposerAttachment],
    chat_key: &str,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let mut row = h_flex().flex_wrap().gap(px(8.0)).px(px(12.0)).pt(px(12.0));
    for att in items {
        let st = state.clone();
        let lb_st = state.clone();
        let key = chat_key.to_owned();
        let aid = att.id.clone();
        let icon = if att.kind == "code" {
            IconName::FileText
        } else {
            IconName::File
        };
        let preview = att.image_preview.clone();
        let size_lbl = (att.byte_len > 0).then(|| format_byte_size(att.byte_len));
        let lead = if let Some(img_arc) = preview.clone() {
            let thumb_img = img_arc.clone();
            let lb_label = att.label.clone();
            let lb_cap = size_lbl
                .as_deref()
                .map(|s| format!("Attached image · {s}"))
                .unwrap_or_else(|| "Attached image".to_owned());
            div()
                .id(SharedString::from(format!("att-img-{slot_tag}-{}", att.id)))
                .size(px(24.0))
                .rounded(px(5.0))
                .overflow_hidden()
                .flex_shrink_0()
                .cursor_pointer()
                .border_1()
                .border_color(palette.hairline)
                .on_click(move |_, _, cx| {
                    lb_st.update(cx, |s, cx| {
                        s.open_lightbox(
                            vec![LightboxImageItem {
                                label: lb_label.clone(),
                                caption: lb_cap.clone(),
                                data_url: None,
                                resource: None,
                                decoded: Some(img_arc.clone()),
                                render_image: None,
                                diagram_source: None,
                            }],
                            0,
                            cx,
                        );
                    });
                })
                .child(
                    img(ImageSource::Image(thumb_img))
                        .size(px(24.0))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element()
        } else {
            Icon::new(icon)
                .size(px(14.0))
                .text_color(palette.text_secondary)
                .into_any_element()
        };
        let mut chip = h_flex()
            .h(px(36.0))
            .pl(px(if preview.is_some() { 6.0 } else { 10.0 }))
            .pr(px(6.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(10.0))
            .bg(palette.row_selected)
            .border_1()
            .border_color(palette.hairline_strong)
            .child(lead)
            .child(
                div()
                    .max_w(px(140.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child(att.label.clone()),
            );
        if let Some(sz) = size_lbl {
            chip = chip.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(sz),
            );
        }
        row = row.child(
            chip.child(
                Button::new(SharedString::from(format!("rm-att-{slot_tag}-{}", att.id)))
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Remove attachment")
                    .on_click(move |_, _, cx| {
                        st.update(cx, |s, cx| s.remove_attachment(&key, &aid, cx));
                    }),
            ),
        );
    }
    row
}

pub(super) fn render_chips_row(
    chips: &[ComposerContextChip],
    chat_key: &str,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let mut row = h_flex().flex_wrap().gap(px(6.0)).px(px(14.0)).pt(px(10.0));
    for chip in chips {
        let st = state.clone();
        let key = chat_key.to_owned();
        let cid = chip.id.clone();
        row = row.child(
            h_flex()
                .h(px(26.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .gap(px(5.0))
                .items_center()
                .rounded_full()
                .bg(palette.fill_soft)
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(chip.label.clone()),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "rm-chip-{slot_tag}-{}",
                        chip.id
                    )))
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Remove context")
                    .on_click(move |_, _, cx| {
                        st.update(cx, |s, cx| s.remove_context_chip(&key, &cid, cx));
                    }),
                ),
        );
    }
    row
}
