use std::borrow::Cow;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::TextEncoding;
pub(crate) use sage_workspace::content_fingerprint as fingerprint;
use sage_workspace::{MAX_EDITABLE_BYTES, encode_text};

pub(crate) fn validate_line_ending(line_ending: &str) -> AppResult<()> {
    if matches!(line_ending, "lf" | "crlf" | "none") {
        Ok(())
    } else {
        Err(AppError::InvalidRequest(
            "line ending must be lf, crlf, or none".into(),
        ))
    }
}

pub(crate) fn detect_line_ending(content: &str) -> AppResult<&'static str> {
    let bytes = content.as_bytes();
    let mut crlf = 0_u64;
    let mut bare_lf = 0_u64;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            if index > 0 && bytes[index - 1] == b'\r' {
                crlf += 1;
            } else {
                bare_lf += 1;
            }
        }
    }
    if crlf > 0 && bare_lf > 0 {
        return Err(AppError::MixedLineEndings);
    }
    Ok(if crlf > 0 {
        "crlf"
    } else if bare_lf > 0 {
        "lf"
    } else {
        "none"
    })
}

fn canonicalize_editor_content(content: &str) -> String {
    content.replace("\r\n", "\n")
}

pub(crate) fn materialize_content(content: &str, line_ending: &str) -> String {
    if line_ending == "crlf" {
        content.replace('\n', "\r\n")
    } else {
        content.into()
    }
}

pub(crate) fn reject_unsupported_content(content: &str) -> AppResult<()> {
    if content.as_bytes().iter().take(8_192).any(|byte| *byte == 0) {
        return Err(AppError::InvalidRequest(
            "binary content cannot be persisted in the editor".into(),
        ));
    }
    if content.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "buffer exceeds the {} MiB editor limit",
            MAX_EDITABLE_BYTES / 1024 / 1024
        )));
    }
    Ok(())
}

pub(crate) fn encode_materialized(
    materialized: &str,
    encoding: TextEncoding,
) -> AppResult<Cow<'_, [u8]>> {
    let bytes = encode_text(materialized, encoding)?;
    reject_oversized_materialized(&bytes)?;
    Ok(bytes)
}

pub(crate) fn reject_oversized_materialized(content: &[u8]) -> AppResult<()> {
    if content.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "encoded buffer exceeds the {} MiB editor limit",
            MAX_EDITABLE_BYTES / 1024 / 1024
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SaveFormatOptions {
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
}

impl SaveFormatOptions {
    pub fn format(self, content: &str) -> String {
        let mut result = if self.trim_trailing_whitespace {
            content
                .split('\n')
                .map(|line| line.trim_end_matches([' ', '\t']))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            content.to_owned()
        };
        if self.insert_final_newline && !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
        result
    }
}

pub(crate) fn prepare_snapshot(
    content: &mut String,
    line_ending: &str,
    revision: u64,
) -> AppResult<String> {
    if revision == 0 {
        return Err(AppError::InvalidRequest(
            "buffer revision must be greater than zero".into(),
        ));
    }
    validate_line_ending(line_ending)?;
    *content = canonicalize_editor_content(content);
    reject_unsupported_content(content)?;
    let materialized = materialize_content(content, line_ending);
    reject_oversized_materialized(materialized.as_bytes())?;
    Ok(fingerprint(materialized.as_bytes()))
}
