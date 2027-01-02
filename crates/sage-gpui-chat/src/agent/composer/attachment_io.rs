//! Bounded background file & image attachment reader (PNG/JPEG/WebP/BMP transcode + text cap).

use std::borrow::Cow;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use gpui::{App, Entity, Image, ImageFormat};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::IMAGE_UPLOAD_BYTES;

use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{ComposerAttachment, WorkbenchState, composer::SECRET_KIND};
use sage_gpui_core::ui::toast;

const MAX_ATTACHMENT_BYTES: usize = 32 * 1024;
const IMAGE_UPLOAD_MB: usize = IMAGE_UPLOAD_BYTES / (1024 * 1024);

type Loaded = Result<ComposerAttachment, String>;

enum ArtifactImageError {
    Unattachable(String),
    LoadFailed(String),
}

pub(super) struct ArtifactImageChip {
    pub chip_key: String,
    pub label: String,
    pub payload: String,
}

pub(super) enum ArtifactImageLookup {
    Raw {
        project_id: String,
        raw: String,
    },
    DbArtifact {
        host: sage_host_protocol::id::HostId,
        project_id: String,
        chat_id: String,
        artifact_id: String,
    },
}

pub(super) fn attach_artifact_image_in_background(
    state: &Entity<WorkbenchState>,
    chat_key: String,
    title: String,
    chip: ArtifactImageChip,
    direct: Option<std::sync::Arc<Image>>,
    lookup: Option<ArtifactImageLookup>,
    cx: &mut App,
) {
    let id = state.update(cx, |s, _| s.next_attachment_id());
    let (state, runtime) = (state.clone(), state.read(cx).runtime.clone());
    cx.spawn(async move |cx| {
        let task_title = title.clone();
        let loaded = cx.background_executor().spawn(async move {
            let loaded = if let Some(image) = direct {
                image_attachment_from(id, &image, &runtime, &task_title, false)
                    .map_err(ArtifactImageError::Unattachable)
            } else if let Some(src) = lookup {
                let resolved = match src {
                    ArtifactImageLookup::Raw { project_id, raw } => Ok((project_id, raw)),
                    ArtifactImageLookup::DbArtifact {
                        host,
                        project_id,
                        chat_id,
                        artifact_id,
                    } => runtime
                        .read_artifact_with_versions_for_host(
                            host,
                            &project_id,
                            &chat_id,
                            &artifact_id,
                            None,
                        )
                        .map(|record| (project_id, record.content))
                        .map_err(|e| e.public_message()),
                };
                resolved
                    .map_err(ArtifactImageError::LoadFailed)
                    .and_then(|(pid, raw)| {
                        sage_gpui_diagrams::mermaid::viewers::load_media_image_raw(
                            &runtime, &pid, &raw,
                        )
                        .map_err(|e| ArtifactImageError::LoadFailed(e.to_string()))
                    })
                    .and_then(|(img, _, _)| {
                        image_attachment_from(id, &img, &runtime, &task_title, false)
                            .map_err(ArtifactImageError::Unattachable)
                    })
            } else {
                Err(ArtifactImageError::LoadFailed(format!(
                    "Could not load image \"{task_title}\"."
                )))
            };
            loaded.map(|mut att| {
                att.label = task_title;
                att
            })
        });
        let result = loaded.await;
        cx.update(|cx| match result {
            Ok(attachment) => {
                state.update(cx, |s, cx| {
                    if s.push_attachment(&chat_key, attachment, cx) {
                        s.upsert_deduped_context_chip(
                            &chat_key,
                            chip.chip_key,
                            chip.label,
                            chip.payload,
                            Vec::new(),
                            cx,
                        );
                        s.push_toast(format!("Attached \"{title}\" to composer."), false);
                        cx.notify();
                    }
                });
            }
            Err(ArtifactImageError::Unattachable(error)) => {
                state.update(cx, |s, cx| {
                    s.upsert_deduped_context_chip(
                        &chat_key,
                        chip.chip_key,
                        chip.label,
                        chip.payload,
                        Vec::new(),
                        cx,
                    );
                    s.push_toast(format!("{error} Added reference only."), true);
                    cx.notify();
                });
            }
            Err(ArtifactImageError::LoadFailed(error)) => toast(&state, error, true, cx),
        });
    })
    .detach();
}

pub(super) fn attach_in_background(
    state: &Entity<WorkbenchState>,
    chat_key: String,
    load: impl FnOnce(&BackendRuntime) -> Vec<Loaded> + Send + 'static,
    cx: &App,
) {
    let (state, runtime) = (state.clone(), state.read(cx).runtime.clone());
    cx.spawn(async move |cx| {
        let loaded = cx
            .background_executor()
            .spawn(async move { load(&runtime) });
        for attachment in loaded.await {
            let has_room = cx.update(|cx| match attachment {
                Ok(attachment) => {
                    state.update(cx, |s, cx| s.push_attachment(&chat_key, attachment, cx))
                }
                Err(error) => {
                    toast(&state, error, true, cx);
                    true
                }
            });
            if !has_room {
                break;
            }
        }
    })
    .detach();
}

fn image_attachment(
    id: String,
    label: String,
    media_type: ImageMediaType,
    bytes: Vec<u8>,
    runtime: &BackendRuntime,
) -> ComposerAttachment {
    runtime.remember_attached_image_name(&bytes, &label);
    ComposerAttachment::image(id, label, media_type, bytes)
}

pub(super) fn attachment_from_clipboard_image(
    id: String,
    image: &Image,
    runtime: &BackendRuntime,
) -> Loaded {
    image_attachment_from(id, image, runtime, "Clipboard image", true)
}

fn image_attachment_from(
    id: String,
    image: &Image,
    runtime: &BackendRuntime,
    name: &str,
    from_clipboard: bool,
) -> Loaded {
    let bytes = image.bytes();
    if bytes.is_empty() {
        return Err(if from_clipboard {
            "Clipboard image is empty.".into()
        } else {
            format!("Image \"{name}\" is empty.")
        });
    }
    let (media_type, ext, bytes) = match image.format() {
        ImageFormat::Png => (ImageMediaType::Png, "png", Cow::Borrowed(bytes)),
        ImageFormat::Jpeg => (ImageMediaType::Jpeg, "jpg", Cow::Borrowed(bytes)),
        ImageFormat::Webp => (ImageMediaType::Webp, "webp", Cow::Borrowed(bytes)),
        ImageFormat::Bmp => {
            let png = sage_acp_service::transcode_clipboard_bmp_to_png(bytes).map_err(|err| {
                if from_clipboard {
                    format!("Could not decode clipboard BMP image: {err}")
                } else {
                    format!("Could not decode BMP image \"{name}\": {err}")
                }
            })?;
            (ImageMediaType::Png, "png", Cow::Owned(png))
        }
        other => {
            return Err(if from_clipboard {
                format!(
                    "Unsupported clipboard image format ({other:?}). Copy as PNG, JPEG, or BMP."
                )
            } else {
                format!(
                    "Unsupported image format ({other:?}) for \"{name}\". Only PNG, JPEG, and BMP can be attached."
                )
            });
        }
    };
    if bytes.is_empty() || bytes.len() > IMAGE_UPLOAD_BYTES {
        return Err(if from_clipboard {
            format!("Clipboard image exceeds the {IMAGE_UPLOAD_MB} MB limit.")
        } else {
            format!("Image \"{name}\" exceeds the {IMAGE_UPLOAD_MB} MB limit.")
        });
    }
    let label = if from_clipboard {
        format!("pasted-image.{ext}")
    } else {
        name.to_owned()
    };
    Ok(image_attachment(
        id,
        label,
        media_type,
        bytes.into_owned(),
        runtime,
    ))
}

pub(super) fn read_bounded_attachment(id: String, path: &Path, runtime: &BackendRuntime) -> Loaded {
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let read = |limit: usize| {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
            .map_err(|err| format!("Could not read {label}: {err}"))?;
        Ok::<_, String>(bytes)
    };
    let image = match ext.as_str() {
        "gif" | "tif" | "tiff" | "ico" | "heic" | "heif" | "avif" => {
            return Err(format!(
                "Unsupported image format (.{ext}) for {label}. Convert to PNG, JPEG, WebP, or BMP."
            ));
        }
        "bmp" => {
            let png =
                sage_acp_service::transcode_clipboard_bmp_to_png(&read(IMAGE_UPLOAD_BYTES * 4)?)
                    .map_err(|err| format!("Could not decode BMP {label}: {err}"))?;
            Some((ImageMediaType::Png, png))
        }
        "png" => Some((ImageMediaType::Png, read(IMAGE_UPLOAD_BYTES)?)),
        "jpg" | "jpeg" => Some((ImageMediaType::Jpeg, read(IMAGE_UPLOAD_BYTES)?)),
        "webp" => Some((ImageMediaType::Webp, read(IMAGE_UPLOAD_BYTES)?)),
        _ => None,
    };
    if let Some((media_type, bytes)) = image {
        if bytes.is_empty() {
            return Err(format!("Image {label} is empty."));
        }
        if bytes.len() > IMAGE_UPLOAD_BYTES {
            return Err(format!(
                "Image {label} exceeds the {IMAGE_UPLOAD_MB} MB attachment limit."
            ));
        }
        return Ok(image_attachment(id, label, media_type, bytes, runtime));
    }

    let kind = match ext.as_str() {
        "svg" => "image",
        "rs" | "ts" | "tsx" | "js" | "py" | "go" | "json" | "toml" | "md" => "code",
        _ => "file",
    };
    let bytes = read(MAX_ATTACHMENT_BYTES)?;
    let truncated = bytes.len() > MAX_ATTACHMENT_BYTES;
    let slice = &bytes[..bytes.len().min(MAX_ATTACHMENT_BYTES)];
    let is_secret = sage_acp_core::path_is_secret(path, false);
    Ok(ComposerAttachment {
        id,
        content: decode_bounded_content(slice, truncated, kind, &label),
        label,
        kind: if is_secret { SECRET_KIND } else { kind }.into(),
        byte_len: slice.len(),
        image_media_type: None,
        image_bytes: None,
        image_preview: None,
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
