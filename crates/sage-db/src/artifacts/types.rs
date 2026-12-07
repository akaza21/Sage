pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary,
    CreateAnnotationInput, CreateArtifactInput, MAX_ANNOTATION_ANCHOR_BYTES,
    MAX_ANNOTATION_COMMENT_BYTES, MAX_ANNOTATION_QUOTE_BYTES, MAX_ANNOTATIONS_PER_ARTIFACT,
    MAX_ARTIFACT_ID_BYTES, MAX_ARTIFACTS_PER_CHAT, MAX_CONTENT_BYTES, MAX_SEGMENT_BYTES,
    MAX_SUMMARY_BYTES, MAX_TITLE_BYTES, MAX_VERSIONS_PER_ARTIFACT, UpdateArtifactInput,
};
use sage_core::error::{AppError, AppResult};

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
