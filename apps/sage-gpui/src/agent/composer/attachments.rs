//! Main-thread attachment file picker (`cx.prompt_for_paths`), bounded reader, and chip rows.

use std::fs::File;
use std::io::Read as _;
use std::path::PathBuf;

use gpui::{
    Context, Entity, IntoElement, ParentElement, PathPromptOptions, SharedString, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::ComposerView;
use crate::state::{ComposerAttachment, ComposerContextChip, WorkbenchState};
use crate::theme::SagePalette;

pub(super) const MAX_ATTACHMENT_BYTES: usize = 32 * 1024;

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
        let key = chat_key.to_owned();
        let aid = att.id.clone();
        let icon = if att.kind == "code" {
            IconName::FileText
        } else {
            IconName::File
        };
        row = row.child(
            h_flex()
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(10.0))
                .bg(palette.row_selected)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(
                    Icon::new(icon)
                        .size(px(14.0))
                        .text_color(palette.text_secondary),
                )
                .child(
                    div()
                        .max_w(px(140.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(att.label.clone()),
                )
                .child(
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

fn read_bounded_attachment(attach_id: String, path: PathBuf) -> Result<ComposerAttachment, String> {
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let kind = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => "image",
        "rs" | "ts" | "tsx" | "js" | "py" | "go" | "json" | "toml" | "md" => "code",
        _ => "file",
    };

    let file = File::open(&path).map_err(|err| format!("Could not read {label}: {err}"))?;
    let mut buf = Vec::with_capacity(MAX_ATTACHMENT_BYTES.min(4096));
    file.take((MAX_ATTACHMENT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("Could not read {label}: {err}"))?;

    let truncated = buf.len() > MAX_ATTACHMENT_BYTES;
    let slice = &buf[..buf.len().min(MAX_ATTACHMENT_BYTES)];
    let content = decode_bounded_content(slice, truncated, kind, &label);

    Ok(ComposerAttachment {
        id: attach_id,
        label,
        kind: kind.into(),
        content,
    })
}

fn decode_bounded_content(slice: &[u8], truncated: bool, kind: &str, label: &str) -> String {
    match std::str::from_utf8(slice) {
        Ok(text) => format_text(text, truncated),
        Err(err) => {
            let valid = err.valid_up_to();
            let trailing = slice.len().saturating_sub(valid);
            if truncated
                && err.error_len().is_none()
                && trailing <= 3
                && let Ok(text) = std::str::from_utf8(&slice[..valid])
            {
                return format_text(text, true);
            }
            format!("Binary file ({kind}): {label}")
        }
    }
}

fn format_text(text: &str, truncated: bool) -> String {
    if truncated {
        format!("{text}\n… (truncated at 32 KiB)")
    } else {
        text.to_owned()
    }
}
