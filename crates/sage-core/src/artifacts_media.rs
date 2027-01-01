use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

pub const MAX_ARTIFACT_BLOB_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ARTIFACT_BLOB_CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ARTIFACT_IMAGE_EDGE_PX: u32 = 8192;
pub const MAX_WORKSPACE_PREVIEW_BYTES: usize = MAX_ARTIFACT_BLOB_BYTES;
pub const MAX_WORKSPACE_TEXT_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
pub const ARTIFACT_MEDIA_MANIFEST_VERSION: u32 = 1;
pub const MAX_ANNOTATION_ANCHOR_JSON_BYTES: usize = 512;
pub const ALLOWED_ANNOTATION_ANCHOR_KINDS: [&str; 6] =
    ["text", "line", "node", "pin", "rect", "widget"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactMediaSource {
    Blob,
    Workspace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactMediaManifest {
    pub sage_media: u32,
    pub source: ArtifactMediaSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    pub mime: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default)]
    pub has_alpha: bool,
}

impl ArtifactMediaManifest {
    pub fn parse(content: &str) -> Option<Self> {
        let s = content.trim();
        if !s.starts_with('{') || !s.contains("\"sageMedia\"") {
            return None;
        }
        let m: Self = serde_json::from_str(s).ok()?;
        m.validate().ok().map(|()| m)
    }

    pub fn validate(&self) -> AppResult<()> {
        let bad = |msg: &str| AppError::InvalidRequest(msg.into());
        if self.sage_media != ARTIFACT_MEDIA_MANIFEST_VERSION {
            return Err(bad("unsupported sageMedia version"));
        }
        if self.mime.trim().is_empty() || self.mime.len() > 128 {
            return Err(bad("invalid media manifest mime"));
        }
        if self.bytes > MAX_ARTIFACT_BLOB_BYTES as u64 {
            return Err(AppError::ResourceLimit(
                "media artifact exceeds 16 MiB".into(),
            ));
        }
        match self.source {
            ArtifactMediaSource::Blob => {
                if !is_valid_sha256_hex(self.sha256.as_deref().unwrap_or_default())
                    || !is_allowed_media_blob_ext(self.ext.as_deref().unwrap_or_default())
                {
                    return Err(bad("blob manifest requires valid sha256 and admitted ext"));
                }
            }
            ArtifactMediaSource::Workspace => {
                let root = self.root_id.as_deref().unwrap_or_default().trim();
                let rel = self.relative_path.as_deref().unwrap_or_default().trim();
                if root.is_empty()
                    || rel.is_empty()
                    || rel.starts_with('/')
                    || rel.contains(['\\', ':'])
                    || rel.split('/').any(|s| matches!(s, "" | "." | ".."))
                {
                    return Err(bad(
                        "workspace manifest requires safe rootId and relativePath",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn to_json_string(&self) -> AppResult<String> {
        self.validate()?;
        serde_json::to_string(self).map_err(|e| AppError::InvalidRequest(e.to_string()))
    }
}

pub fn is_valid_sha256_hex(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_allowed_media_blob_ext(ext: &str) -> bool {
    !ext.eq_ignore_ascii_case("svg") && mime_for_media_ext(ext).is_some()
}

pub fn mime_for_media_ext(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialAnchor {
    pub x: f32,
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f32>,
}

impl SpatialAnchor {
    pub fn pin(x: f32, y: f32) -> Self {
        Self {
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
            w: None,
            h: None,
        }
    }

    pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Self {
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        Self {
            x,
            y,
            w: Some(w.clamp(0.001, (1.0 - x).max(0.001))),
            h: Some(h.clamp(0.001, (1.0 - y).max(0.001))),
        }
    }

    pub fn kind_str(self) -> &'static str {
        if self.w.is_some() && self.h.is_some() {
            "rect"
        } else {
            "pin"
        }
    }

    pub fn validate(self) -> AppResult<()> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let ok = unit(self.x)
            && unit(self.y)
            && match (self.w, self.h) {
                (None, None) => true,
                (Some(w), Some(h)) => {
                    w.is_finite()
                        && h.is_finite()
                        && w > 0.0
                        && h > 0.0
                        && self.x + w <= 1.005
                        && self.y + h <= 1.005
                }
                _ => false,
            };
        ok.then_some(())
            .ok_or_else(|| AppError::InvalidRequest("invalid spatial anchor".into()))
    }

    pub fn parse(kind: &str, json: Option<&str>) -> Option<Self> {
        let parsed: Self = matches!(kind, "pin" | "rect")
            .then_some(())
            .and_then(|()| serde_json::from_str(json?).ok())?;
        (parsed.validate().is_ok() && parsed.kind_str() == kind).then_some(parsed)
    }

    pub fn format_label(self) -> String {
        let pct = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round() as u32;
        match (self.w, self.h) {
            (Some(w), Some(h)) => format!(
                "(x: {}%, y: {}%, w: {}%, h: {}%)",
                pct(self.x),
                pct(self.y),
                pct(w),
                pct(h)
            ),
            _ => format!("(x: {}%, y: {}%)", pct(self.x), pct(self.y)),
        }
    }

    pub fn to_json_string(self) -> AppResult<String> {
        self.validate()?;
        serde_json::to_string(&self).map_err(|e| AppError::InvalidRequest(e.to_string()))
    }
}

fn sanitize_anchor_json_str(raw: &str, max_chars: usize, max_json_bytes: usize) -> Option<String> {
    let mut clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect();
    while !clean.is_empty() {
        if let Ok(encoded) = serde_json::to_string(&clean)
            && encoded.len() <= max_json_bytes
        {
            return Some(encoded);
        }
        clean.pop();
    }
    None
}

pub fn format_widget_anchor_json(block_kind: &str, path: &str, label: Option<&str>) -> String {
    let kind_json =
        sanitize_anchor_json_str(block_kind, 24, 28).unwrap_or_else(|| "\"Block\"".to_owned());
    let path_json = sanitize_anchor_json_str(path, 64, 66).unwrap_or_else(|| "\"0\"".to_owned());
    match label.and_then(|value| sanitize_anchor_json_str(value, 80, 92)) {
        Some(label_json) => {
            format!(r#"{{"kind":{kind_json},"path":{path_json},"label":{label_json}}}"#)
        }
        None => format!(r#"{{"kind":{kind_json},"path":{path_json}}}"#),
    }
}

pub fn format_widget_anchor(block_kind: &str, path: &str, label: Option<&str>) -> String {
    let inner = format_widget_anchor_json(block_kind, path, label);
    format!(r#"{{"anchor_kind":"widget","anchor_json":{inner}}}"#)
}

pub fn is_valid_annotation_anchor_json(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_ANNOTATION_ANCHOR_JSON_BYTES
        && !trimmed.contains('\0')
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
}
