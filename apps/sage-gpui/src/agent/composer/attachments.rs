//! Main-thread attachment file picker (`cx.prompt_for_paths`), bounded reader, and chip rows.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    Context, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, Window, div, img, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::IMAGE_UPLOAD_BYTES;

use super::ComposerView;
use super::attachment_io::read_bounded_attachment;
use super::native_picker::remember_attached_image_name;
use crate::native_dialog::{FileFilter, pick_single_file};
use crate::state::{ComposerAttachment, ComposerContextChip, LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn prompt_and_load_attachment(
    state: Entity<WorkbenchState>,
    chat_key: String,
    attach_id: String,
    initial_dir: Option<PathBuf>,
    window: &Window,
    cx: &mut Context<ComposerView>,
) {
    let filters = vec![
        FileFilter {
            label: "All files (*.*)",
            pattern: "*.*",
        },
        FileFilter {
            label: "Images (*.png, *.jpg, *.jpeg, *.webp, *.bmp)",
            pattern: "*.png;*.jpg;*.jpeg;*.webp;*.bmp",
        },
    ];
    pick_single_file(
        window,
        "Attach file",
        initial_dir,
        filters,
        move |path, cx| {
            cx.spawn(async move |cx| {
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
        },
        cx,
    );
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
    let label = format!("pasted-image.{ext}");
    remember_attached_image_name(&raw, &label);
    Ok(ComposerAttachment {
        id: attach_id,
        label,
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
    let mut wrap = v_flex().gap(px(6.0)).px(px(14.0)).pt(px(10.0));
    let mut row = h_flex().flex_wrap().gap(px(6.0));
    let mut expanded_lists = Vec::new();
    for chip in chips {
        let st = state.clone();
        let key = chat_key.to_owned();
        let cid = chip.id.clone();
        let has_details = !chip.details.is_empty();
        let st_exp = state.clone();
        let key_exp = chat_key.to_owned();
        let cid_exp = chip.id.clone();
        let pill_id = SharedString::from(format!("chip-{slot_tag}-{}", chip.id));
        let dbg_pill = pill_id.to_string();
        let mut pill = h_flex()
            .id(pill_id)
            .debug_selector(move || dbg_pill.clone())
            .h(px(26.0))
            .pl(px(9.0))
            .pr(px(4.0))
            .gap(px(5.0))
            .items_center()
            .rounded_full()
            .bg(palette.fill_soft);
        if has_details {
            pill = pill
                .cursor_pointer()
                .hover(|h| h.bg(palette.row_hover))
                .on_click(move |_, _, cx| {
                    st_exp.update(cx, |s, cx| {
                        s.toggle_context_chip_expanded(&key_exp, &cid_exp, cx);
                    });
                });
        }
        let icon_el: gpui::AnyElement = if has_details {
            Icon::new(AssetIcon::MessageSquare)
                .size(px(12.0))
                .text_color(palette.text_muted)
                .into_any_element()
        } else {
            Icon::new(IconName::FileText)
                .size(px(12.0))
                .text_color(palette.text_muted)
                .into_any_element()
        };
        row = row.child(
            pill.child(icon_el)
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
                    .tooltip(if has_details {
                        "Remove annotations attachment"
                    } else {
                        "Remove context"
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        st.update(cx, |s, cx| s.remove_context_chip(&key, &cid, cx));
                    }),
                ),
        );
        if has_details && chip.expanded {
            let mut details_box = v_flex()
                .debug_selector(|| "composer-annotations-expanded".into())
                .px(px(10.0))
                .py(px(6.0))
                .gap(px(3.0))
                .rounded(px(8.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline);
            for line in &chip.details {
                details_box = details_box.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(line.clone()),
                );
            }
            if !chip.images.is_empty() {
                let mut thumbs = h_flex().flex_wrap().gap(px(4.0)).pt(px(2.0));
                for (mt, bytes) in chip.images.iter().take(8) {
                    let fmt = match mt {
                        ImageMediaType::Png => ImageFormat::Png,
                        ImageMediaType::Jpeg => ImageFormat::Jpeg,
                        ImageMediaType::Webp => ImageFormat::Webp,
                    };
                    thumbs = thumbs.child(
                        div()
                            .size(px(24.0))
                            .rounded(px(4.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(palette.hairline)
                            .child(
                                img(ImageSource::Image(Arc::new(Image::from_bytes(
                                    fmt,
                                    bytes.clone(),
                                ))))
                                .size(px(24.0))
                                .object_fit(ObjectFit::Cover),
                            ),
                    );
                }
                details_box = details_box.child(thumbs);
            }
            expanded_lists.push(details_box);
        }
    }
    wrap = wrap.child(row);
    for list in expanded_lists {
        wrap = wrap.child(list);
    }
    wrap
}
