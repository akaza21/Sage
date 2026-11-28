use serde_json::Value;

use crate::acp::bindings::pi::{
    decode::redact_tool_output,
    protocol::{AdapterError, AdapterOutput},
};

pub(super) fn tool_text(result: Option<&Value>) -> Result<Option<String>, AdapterError> {
    let Some(result) = result else {
        return Ok(None);
    };
    let content = result
        .get("content")
        .and_then(Value::as_array)
        .ok_or(AdapterError::Malformed)?;
    let mut text = String::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let part = block
            .get("text")
            .and_then(Value::as_str)
            .ok_or(AdapterError::Malformed)?;
        if text.len().saturating_add(part.len()) > 65_536 {
            return Ok(Some("[Tool output exceeds Sage summary limit]".into()));
        }
        text.push_str(part);
    }
    Ok((!text.is_empty()).then(|| redact_tool_output(&text)))
}

pub(super) fn tool_images(result: Option<&Value>) -> Result<Vec<AdapterOutput>, AdapterError> {
    let Some(result) = result else {
        return Ok(Vec::new());
    };
    let content = result
        .get("content")
        .and_then(Value::as_array)
        .ok_or(AdapterError::Malformed)?;
    let mut images = Vec::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        if images.len() >= 4 {
            return Err(AdapterError::Limit("images per tool result"));
        }
        let media_type = block
            .get("mimeType")
            .and_then(Value::as_str)
            .ok_or(AdapterError::Malformed)?;
        let data = block
            .get("data")
            .and_then(Value::as_str)
            .ok_or(AdapterError::Malformed)?;
        if media_type.len() > 64 || data.len() > sage_acp_protocol::intent::IMAGE_BASE64_MAX {
            images.push(AdapterOutput::Unsupported {
                kind: "pi_image_oversize".into(),
            });
            continue;
        }
        images.push(AdapterOutput::Image {
            media_type: media_type.to_owned(),
            data: data.to_owned(),
        });
    }
    Ok(images)
}

/// The command of Pi's shell tool, within what Sage's approval card admits.
/// An extension can reuse the name with another schema, so anything else is
/// dropped; the runtime sanitizes the text before it is shown.
pub(super) fn shell_command(name: &str, args: Option<&Value>) -> Option<String> {
    if !matches!(name, "bash" | "powershell") {
        return None;
    }
    args?
        .get("command")?
        .as_str()
        .filter(|command| {
            !command.trim().is_empty()
                && command.len() <= crate::acp::bindings::pi::bridge::files::MAX_COMMAND_BYTES
        })
        .map(str::to_owned)
}

/// Pi's shell result carries the exit code in `structuredContent`.
pub(super) fn tool_exit_code(result: Option<&Value>) -> Option<i32> {
    result?
        .get("structuredContent")?
        .get("exit_code")?
        .as_i64()
        .and_then(|code| i32::try_from(code).ok())
}
