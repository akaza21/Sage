use sage_core::artifacts::{MAX_ARTIFACT_ID_BYTES, MAX_CONTENT_BYTES, MAX_SEGMENT_BYTES};
use sage_core::error::{AppError, AppResult};
use sage_core::win32_path::windows_reserved_device_name;

pub(crate) fn validate_chat(project_id: &str, chat_id: &str) -> AppResult<()> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)
}

pub(crate) fn validate_artifact(project_id: &str, chat_id: &str, id: &str) -> AppResult<()> {
    validate_chat(project_id, chat_id)?;
    validate_artifact_id(id)
}

pub(crate) fn not_found(id: &str) -> AppError {
    AppError::InvalidRequest(format!("artifact '{id}' was not found"))
}

fn validate_path_segment(label: &str, value: &str, max_bytes: usize) -> AppResult<()> {
    if value.is_empty() || value.len() > max_bytes {
        return invalid(format!("{label} must be 1..={max_bytes} bytes"));
    }
    if value.starts_with('.')
        || value.contains("..")
        || value
            .bytes()
            .any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
    {
        return invalid(format!("{label} contains unsupported path characters"));
    }
    if windows_reserved_device_name(value) {
        return invalid(format!("{label} uses a reserved device name"));
    }
    Ok(())
}

pub(crate) fn validate_artifact_id(value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_ARTIFACT_ID_BYTES {
        return invalid(format!(
            "artifact id must be 1..={MAX_ARTIFACT_ID_BYTES} bytes"
        ));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || windows_reserved_device_name(value)
    {
        return invalid("artifact id may contain only ASCII letters, digits, '-' or '_'");
    }
    Ok(())
}

pub(crate) fn validate_single_line_text(
    label: &str,
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> AppResult<String> {
    let line = value.trim().replace(['\r', '\n', '\t'], " ");
    validate_length(label, &line, max_bytes, allow_empty)?;
    if line.chars().any(char::is_control) {
        return invalid(format!("{label} contains invalid control characters"));
    }
    Ok(line)
}

pub(crate) fn validate_content(value: &str) -> AppResult<()> {
    if value.contains('\0') {
        return invalid("artifact content must not contain NUL bytes");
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
) -> AppResult<String> {
    let text = value.trim();
    validate_length(label, text, max_bytes, false)?;
    if text.contains('\0') {
        return invalid(format!("{label} contains NUL bytes"));
    }
    Ok(text.to_owned())
}

fn validate_length(label: &str, text: &str, max_bytes: usize, allow_empty: bool) -> AppResult<()> {
    if !allow_empty && text.is_empty() {
        return invalid(format!("{label} must not be empty"));
    }
    if text.len() > max_bytes {
        return invalid(format!("{label} exceeds {max_bytes} bytes"));
    }
    Ok(())
}

fn invalid<T>(reason: impl Into<String>) -> AppResult<T> {
    Err(AppError::InvalidRequest(reason.into()))
}
