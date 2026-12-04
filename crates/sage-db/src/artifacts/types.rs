use sage_core::error::{AppError, AppResult};

pub const MAX_ARTIFACT_ID_BYTES: usize = 64;
pub const MAX_SEGMENT_BYTES: usize = 128;
pub const MAX_TITLE_BYTES: usize = 160;
pub const MAX_SUMMARY_BYTES: usize = 400;
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;
pub const MAX_ARTIFACTS_PER_CHAT: usize = 128;
pub const MAX_VERSIONS_PER_ARTIFACT: i64 = 200;
pub const MAX_ANNOTATIONS_PER_ARTIFACT: usize = 64;
pub const MAX_ANNOTATION_QUOTE_BYTES: usize = 1024;
pub const MAX_ANNOTATION_ANCHOR_BYTES: usize = 256;
pub const MAX_ANNOTATION_COMMENT_BYTES: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Markdown,
    Diagram,
    Html,
}

impl ArtifactKind {
    pub fn parse(value: &str) -> AppResult<Self> {
        match value {
            "markdown" => Ok(Self::Markdown),
            "diagram" => Ok(Self::Diagram),
            "html" => Ok(Self::Html),
            _ => Err(AppError::InvalidRequest(
                "artifact kind must be one of markdown, diagram, or html".into(),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Diagram => "diagram",
            Self::Html => "html",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Diagram => "mmd",
            Self::Html => "html",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateArtifactInput {
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub id: String,
    pub title: String,
    pub kind: ArtifactKind,
    pub content: String,
    pub summary: String,
    pub actionable: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArtifactInput {
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub id: String,
    pub content: String,
    pub summary: Option<String>,
    pub title: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactVersionSummary {
    pub version: i64,
    pub title: String,
    pub summary: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSummary {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub title: String,
    pub kind: ArtifactKind,
    pub summary: String,
    pub actionable: bool,
    pub version: i64,
    pub unresolved_annotation_count: usize,
    pub resolved_annotation_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactAnnotation {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: i64,
    pub quote: String,
    pub anchor: String,
    pub comment: String,
    pub resolved: bool,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRecord {
    pub summary: ArtifactSummary,
    pub content: String,
    pub requested_version: i64,
    pub versions: Vec<ArtifactVersionSummary>,
    pub unresolved_annotations: Vec<ArtifactAnnotation>,
    pub annotations: Vec<ArtifactAnnotation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAnnotationInput {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: Option<i64>,
    pub quote: String,
    pub anchor: String,
    pub comment: String,
    pub now_ms: i64,
}

pub(crate) fn validate_path_segment(label: &str, value: &str, max_bytes: usize) -> AppResult<()> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(AppError::InvalidRequest(format!(
            "{label} must be 1..={max_bytes} bytes"
        )));
    }
    if value.starts_with('.')
        || value.contains("..")
        || value
            .bytes()
            .any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
    {
        return Err(AppError::InvalidRequest(format!(
            "{label} contains unsupported path characters"
        )));
    }
    let stem = value.split('.').next().unwrap_or(value);
    if is_windows_reserved_stem(stem) {
        return Err(AppError::InvalidRequest(format!(
            "{label} uses a reserved device name"
        )));
    }
    Ok(())
}

pub(crate) fn validate_artifact_id(value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_ARTIFACT_ID_BYTES {
        return Err(AppError::InvalidRequest(format!(
            "artifact id must be 1..={MAX_ARTIFACT_ID_BYTES} bytes"
        )));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || is_windows_reserved_stem(value)
    {
        return Err(AppError::InvalidRequest(
            "artifact id may contain only ASCII letters, digits, '-' or '_'".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_single_line_text(
    label: &str,
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> AppResult<String> {
    let normalized: String = value
        .trim()
        .chars()
        .map(|ch| {
            if matches!(ch, '\r' | '\n' | '\t') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    if !allow_empty && normalized.is_empty() {
        return Err(AppError::InvalidRequest(format!(
            "{label} must not be empty"
        )));
    }
    if normalized.len() > max_bytes {
        return Err(AppError::InvalidRequest(format!(
            "{label} exceeds {max_bytes} bytes"
        )));
    }
    if normalized.chars().any(|ch| ch.is_control()) {
        return Err(AppError::InvalidRequest(format!(
            "{label} contains invalid control characters"
        )));
    }
    Ok(normalized)
}

pub(crate) fn validate_content(value: &str) -> AppResult<()> {
    if value.contains('\0') {
        return Err(AppError::InvalidRequest(
            "artifact content must not contain NUL bytes".into(),
        ));
    }
    if value.len() > MAX_CONTENT_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "artifact content exceeds {MAX_CONTENT_BYTES} bytes (512 KiB)"
        )));
    }
    Ok(())
}

pub(crate) fn validate_bounded_text(
    label: &str,
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> AppResult<String> {
    let trimmed = value.trim();
    if !allow_empty && trimmed.is_empty() {
        return Err(AppError::InvalidRequest(format!(
            "{label} must not be empty"
        )));
    }
    if trimmed.len() > max_bytes {
        return Err(AppError::InvalidRequest(format!(
            "{label} exceeds {max_bytes} bytes"
        )));
    }
    if trimmed.contains('\0') {
        return Err(AppError::InvalidRequest(format!(
            "{label} contains NUL bytes"
        )));
    }
    Ok(trimmed.to_owned())
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}
