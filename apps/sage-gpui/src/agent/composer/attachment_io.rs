//! Bounded background file & image attachment reader (PNG/JPEG/WebP/BMP transcode + text cap).

use std::fs::File;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::IMAGE_UPLOAD_BYTES;

use crate::runtime::BackendRuntime;
use crate::state::ComposerAttachment;

pub(super) const MAX_ATTACHMENT_BYTES: usize = 32 * 1024;

pub(super) fn read_bounded_attachment(
    attach_id: String,
    path: PathBuf,
    runtime: &BackendRuntime,
) -> Result<ComposerAttachment, String> {
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "gif" | "tif" | "tiff" | "ico" | "heic" | "heif" | "avif"
    ) {
        return Err(format!(
            "Unsupported image format (.{ext}) for {label}. Convert to PNG, JPEG, WebP, or BMP."
        ));
    }
    if ext == "bmp" {
        let file = File::open(&path).map_err(|err| format!("Could not read {label}: {err}"))?;
        let mut raw_bmp = Vec::new();
        file.take((IMAGE_UPLOAD_BYTES * 4 + 1) as u64)
            .read_to_end(&mut raw_bmp)
            .map_err(|err| format!("Could not read {label}: {err}"))?;
        let png = sage_acp_service::transcode_clipboard_bmp_to_png(&raw_bmp)
            .map_err(|err| format!("Could not decode BMP {label}: {err}"))?;
        if png.is_empty() || png.len() > IMAGE_UPLOAD_BYTES {
            return Err(format!(
                "Image {label} exceeds the {} MB attachment limit.",
                IMAGE_UPLOAD_BYTES / (1024 * 1024)
            ));
        }
        let byte_len = png.len();
        runtime.remember_attached_image_name(&png, &label);
        let preview = Arc::new(Image::from_bytes(ImageFormat::Png, png.clone()));
        return Ok(ComposerAttachment {
            id: attach_id,
            label,
            kind: "image".into(),
            content: String::new(),
            byte_len,
            image_media_type: Some(ImageMediaType::Png),
            image_bytes: Some(png),
            image_preview: Some(preview),
        });
    }
    let raster = match ext.as_str() {
        "png" => Some((ImageMediaType::Png, ImageFormat::Png)),
        "jpg" | "jpeg" => Some((ImageMediaType::Jpeg, ImageFormat::Jpeg)),
        "webp" => Some((ImageMediaType::Webp, ImageFormat::Webp)),
        _ => None,
    };
    if let Some((media_type, img_fmt)) = raster {
        let file = File::open(&path).map_err(|err| format!("Could not read {label}: {err}"))?;
        let mut buf = Vec::new();
        file.take((IMAGE_UPLOAD_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|err| format!("Could not read {label}: {err}"))?;
        if buf.is_empty() {
            return Err(format!("Image {label} is empty."));
        }
        if buf.len() > IMAGE_UPLOAD_BYTES {
            return Err(format!(
                "Image {label} exceeds the {} MB attachment limit.",
                IMAGE_UPLOAD_BYTES / (1024 * 1024)
            ));
        }
        let byte_len = buf.len();
        runtime.remember_attached_image_name(&buf, &label);
        let preview = Arc::new(Image::from_bytes(img_fmt, buf.clone()));
        return Ok(ComposerAttachment {
            id: attach_id,
            label,
            kind: "image".into(),
            content: String::new(),
            byte_len,
            image_media_type: Some(media_type),
            image_bytes: Some(buf),
            image_preview: Some(preview),
        });
    }

    let kind = match ext.as_str() {
        "svg" => "image",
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
