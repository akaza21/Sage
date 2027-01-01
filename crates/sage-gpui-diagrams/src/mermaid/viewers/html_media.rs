use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use uuid::Uuid;

use super::DiagramViewerError;

pub const MAX_MEDIA_BLOB_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_MEDIA_RANGE_SLICE_BYTES: usize = 2 * 1024 * 1024;

pub const ALLOWED_VIDEO_MIMES: &[&str] = &["video/mp4", "video/webm", "video/quicktime"];
pub const ALLOWED_AUDIO_MIMES: &[&str] = &[
    "audio/mpeg",
    "audio/mp4",
    "audio/wav",
    "audio/x-wav",
    "audio/ogg",
    "audio/flac",
    "audio/webm",
];

#[derive(Clone, Debug)]
pub struct MediaBlob {
    pub bytes: Arc<[u8]>,
    pub mime: &'static str,
    pub nonce: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaRangeResponse {
    Full { start: usize, end: usize },
    Partial { start: usize, end: usize },
    Unsatisfiable,
}

pub fn allowlisted_media_mime(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    let base = lower.split(';').next().unwrap_or("").trim();
    ALLOWED_VIDEO_MIMES
        .iter()
        .chain(ALLOWED_AUDIO_MIMES.iter())
        .copied()
        .find(|mime| *mime == base)
}

pub fn is_audio_mime(mime: &str) -> bool {
    ALLOWED_AUDIO_MIMES.contains(&mime)
}

impl MediaBlob {
    pub fn new(bytes: Arc<[u8]>, mime: &str) -> Result<Self, DiagramViewerError> {
        let mime = allowlisted_media_mime(mime).ok_or_else(|| {
            DiagramViewerError::Media("Unsupported media MIME type for sandbox playback.".into())
        })?;
        if bytes.is_empty() {
            return Err(DiagramViewerError::InvalidInput(
                "Media payload is empty.".into(),
            ));
        }
        if bytes.len() > MAX_MEDIA_BLOB_BYTES {
            return Err(DiagramViewerError::InvalidInput(format!(
                "Media payload exceeds the {} MiB sandbox limit.",
                MAX_MEDIA_BLOB_BYTES / (1024 * 1024)
            )));
        }
        Ok(Self {
            bytes,
            mime,
            nonce: Uuid::new_v4().to_string(),
        })
    }

    pub fn from_data_url(raw: &str) -> Result<Self, DiagramViewerError> {
        let trimmed = raw.trim();
        let rest = trimmed.strip_prefix("data:").ok_or_else(|| {
            DiagramViewerError::InvalidInput("Media source is not a data URL.".into())
        })?;
        let (meta, body) = rest.split_once(";base64,").ok_or_else(|| {
            DiagramViewerError::InvalidInput("Media data URL must be base64-encoded.".into())
        })?;
        let mime = allowlisted_media_mime(meta).ok_or_else(|| {
            DiagramViewerError::Media("Unsupported media MIME type in data URL.".into())
        })?;
        let estimated = (body.len() / 4).saturating_mul(3);
        if estimated > MAX_MEDIA_BLOB_BYTES.saturating_add(4) {
            return Err(DiagramViewerError::InvalidInput(format!(
                "Media payload exceeds the {} MiB sandbox limit.",
                MAX_MEDIA_BLOB_BYTES / (1024 * 1024)
            )));
        }
        let decoded = STANDARD.decode(body.trim()).map_err(|_| {
            DiagramViewerError::InvalidInput("Invalid base64 media payload.".into())
        })?;
        Self::new(Arc::from(decoded), mime)
    }

    pub fn is_audio(&self) -> bool {
        is_audio_mime(self.mime)
    }
}

pub fn is_data_url_prefix(raw: &str) -> bool {
    raw.get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
}

pub fn extension_for_media_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "video/quicktime" => Some("mov"),
        "audio/mpeg" => Some("mp3"),
        "audio/mp4" => Some("m4a"),
        "audio/wav" | "audio/x-wav" => Some("wav"),
        "audio/ogg" => Some("ogg"),
        "audio/flac" => Some("flac"),
        "audio/webm" => Some("webm"),
        _ => None,
    }
}

pub fn is_playable_media_source(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(m) = sage_core::artifacts::ArtifactMediaManifest::parse(trimmed) {
        return m.bytes > 0 && allowlisted_media_mime(&m.mime).is_some();
    }
    is_data_url_prefix(trimmed)
}

pub fn load_media_blob_for_source(
    rt: &sage_gpui_core::runtime::BackendRuntime,
    pid: &str,
    source: &str,
) -> Result<MediaBlob, DiagramViewerError> {
    let trimmed = source.trim();
    if let Some(m) = sage_core::artifacts::ArtifactMediaManifest::parse(trimmed) {
        if m.bytes > sage_core::artifacts::MAX_ARTIFACT_BLOB_BYTES as u64 {
            return Err(DiagramViewerError::InvalidInput(format!(
                "Media file exceeds the {} MiB sandbox limit.",
                sage_core::artifacts::MAX_ARTIFACT_BLOB_BYTES / (1024 * 1024)
            )));
        }
        let mime = allowlisted_media_mime(&m.mime).ok_or_else(|| {
            DiagramViewerError::Media("Unsupported media format for sandbox playback.".into())
        })?;
        let bytes = match m.source {
            sage_core::artifacts::ArtifactMediaSource::Blob => {
                let sha = m
                    .sha256
                    .as_deref()
                    .ok_or_else(|| DiagramViewerError::InvalidInput("Missing sha256".into()))?;
                let ext = m
                    .ext
                    .as_deref()
                    .ok_or_else(|| DiagramViewerError::InvalidInput("Missing ext".into()))?;
                let (b, _) = rt
                    .read_artifact_blob_all(pid, sha, ext)
                    .map_err(|e| DiagramViewerError::Media(e.public_message()))?;
                b
            }
            sage_core::artifacts::ArtifactMediaSource::Workspace => {
                let root_id = m
                    .root_id
                    .clone()
                    .ok_or_else(|| DiagramViewerError::InvalidInput("Missing rootId".into()))?;
                let relative_path = m.relative_path.clone().ok_or_else(|| {
                    DiagramViewerError::InvalidInput("Missing relativePath".into())
                })?;
                let res = sage_domain::resource::ResourceRef {
                    root_id,
                    relative_path,
                };
                let (b, _, _) = rt
                    .read_workspace_preview_all(pid, &res)
                    .map_err(|e| DiagramViewerError::Media(e.public_message()))?;
                b
            }
        };
        return MediaBlob::new(Arc::from(bytes), mime);
    }
    MediaBlob::from_data_url(trimmed)
}

pub fn parse_byte_range(range_header: Option<&str>, total_len: usize) -> MediaRangeResponse {
    if total_len == 0 {
        return MediaRangeResponse::Unsatisfiable;
    }
    let Some(raw) = range_header.map(str::trim).filter(|s| !s.is_empty()) else {
        let end = total_len - 1;
        return MediaRangeResponse::Full { start: 0, end };
    };
    let Some(spec) = raw.strip_prefix("bytes=").map(str::trim) else {
        return MediaRangeResponse::Unsatisfiable;
    };
    if spec.contains(',') {
        return MediaRangeResponse::Unsatisfiable;
    }
    let Some((left, right)) = spec.split_once('-') else {
        return MediaRangeResponse::Unsatisfiable;
    };
    let (left, right) = (left.trim(), right.trim());
    let cap_end = |start: usize, requested: usize| {
        let max_end = start
            .saturating_add(MAX_MEDIA_RANGE_SLICE_BYTES.saturating_sub(1))
            .min(total_len - 1);
        requested.min(max_end)
    };
    match (left.is_empty(), right.is_empty()) {
        (true, true) => MediaRangeResponse::Unsatisfiable,
        (true, false) => {
            let Ok(suffix) = right.parse::<usize>() else {
                return MediaRangeResponse::Unsatisfiable;
            };
            if suffix == 0 {
                return MediaRangeResponse::Unsatisfiable;
            }
            let capped = suffix.min(MAX_MEDIA_RANGE_SLICE_BYTES).min(total_len);
            let start = total_len - capped;
            MediaRangeResponse::Partial {
                start,
                end: total_len - 1,
            }
        }
        (false, true) => {
            let Ok(start) = left.parse::<usize>() else {
                return MediaRangeResponse::Unsatisfiable;
            };
            if start >= total_len {
                return MediaRangeResponse::Unsatisfiable;
            }
            MediaRangeResponse::Partial {
                start,
                end: cap_end(start, total_len - 1),
            }
        }
        (false, false) => {
            let (Ok(start), Ok(end)) = (left.parse::<usize>(), right.parse::<usize>()) else {
                return MediaRangeResponse::Unsatisfiable;
            };
            if start >= total_len || start > end {
                return MediaRangeResponse::Unsatisfiable;
            }
            MediaRangeResponse::Partial {
                start,
                end: cap_end(start, end),
            }
        }
    }
}

pub fn build_media_player_html(is_audio: bool, media_url: &str, title: &str) -> String {
    let escaped_title = escape_html(title);
    let escaped_url = escape_html(media_url);
    let tag = if is_audio { "audio" } else { "video" };
    let media_class = if is_audio { "sage-audio" } else { "sage-video" };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{escaped_title}</title>\
<style>html{{margin:0;height:100%}}body{{margin:0;height:100%;background:var(--sage-bg);color:var(--sage-fg);font:13px/1.4 var(--sage-font-sans);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;padding:12px;box-sizing:border-box}}\
.sage-video{{width:100%;max-height:100%;border-radius:8px;background:#000}}\
.sage-audio{{width:100%;max-width:460px}}\
#err{{display:none;color:var(--sage-danger);font-size:12px;text-align:center}}</style></head>\
<body><{tag} id=\"player\" class=\"{media_class}\" src=\"{escaped_url}\" controls autoplay playsinline preload=\"metadata\"></{tag}>\
<div id=\"err\">Codec not supported in embedded player. Use Open in System Player.</div>\
<script>const p=document.getElementById('player');const e=document.getElementById('err');\
p.addEventListener('error',()=>{{e.style.display='block';if(window.sage&&window.sage.notifyMediaError){{window.sage.notifyMediaError('Codec not supported in embedded player.');}}}});</script></body></html>"
    )
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
