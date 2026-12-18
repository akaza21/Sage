use serde_json::Value;

use sage_acp_core::{ToolInsertOutcome, ToolLookup};

use crate::{
    decode::{bounded_string, external_id},
    protocol::{AdapterError, AdapterOutput, ToolOutcome},
    translator::PiTranslator,
};

const MAX_TOOL_OUTPUT_BYTES: usize = 65_536;

impl PiTranslator {
    pub(super) fn tool_start(&mut self, value: &Value) -> Result<Vec<AdapterOutput>, AdapterError> {
        let id = required_tool_id(value)?;
        let name = bounded_string(
            value.get("toolName").or_else(|| value.get("tool_name")),
            128,
        )?
        .ok_or(AdapterError::Malformed)?;
        if name != "read" && !self.bridge_tools {
            self.live_turn()?.authority_denied = true;
            return Ok(vec![AdapterOutput::AuthorityBlocked {
                external_id: id,
                tool: name,
            }]);
        }
        let path = value
            .get("args")
            .filter(|_| {
                matches!(
                    name.as_str(),
                    "read" | "write" | "edit" | "grep" | "find" | "ls"
                )
            })
            .and_then(|args| args.get("path"))
            .and_then(Value::as_str)
            .filter(|path| {
                path.len()
                    <= sage_core::limits::LIMITS
                        .wire
                        .absolute_path_bytes_native_only as usize
                    && !path.contains('\0')
            })
            .map(str::to_owned);
        let command = shell_command(&name, value.get("args"));
        let detail = tool_detail(&name, value.get("args"));
        let turn = self.live_turn()?;
        match turn.tools.lookup(&id) {
            ToolLookup::Present(_) => return Ok(vec![AdapterOutput::DuplicateIgnored]),
            ToolLookup::Tombstoned => return Ok(vec![AdapterOutput::LateIgnored]),
            ToolLookup::Unknown => {}
        }
        if matches!(
            turn.tools.insert(id.clone(), None),
            ToolInsertOutcome::ActiveCapReached
        ) {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        Ok(vec![AdapterOutput::ToolStarted {
            external_id: id,
            name,
            path,
            command,
            detail,
        }])
    }

    pub(super) fn tool_update(
        &mut self,
        value: &Value,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let id = required_tool_id(value)?;
        let state = match self.live_turn()?.tools.lookup(&id) {
            ToolLookup::Present(state) => state,
            ToolLookup::Tombstoned => return Ok(vec![AdapterOutput::LateIgnored]),
            ToolLookup::Unknown => return Err(AdapterError::Correlation),
        };
        if state.is_some() {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        let output = tool_text(
            value
                .get("partialResult")
                .or_else(|| value.get("partial_result")),
        )?;
        Ok(vec![AdapterOutput::ToolUpdated {
            external_id: id,
            output,
        }])
    }

    pub(super) fn tool_end(&mut self, value: &Value) -> Result<Vec<AdapterOutput>, AdapterError> {
        let id = required_tool_id(value)?;
        let failed = value
            .get("isError")
            .or_else(|| value.get("is_error"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let outcome = match (failed, self.live_turn()?.lifecycle.stopping()) {
            (false, _) => ToolOutcome::Completed,
            (true, true) => ToolOutcome::Cancelled,
            (true, false) => ToolOutcome::Failed,
        };
        let output = tool_text(value.get("result"))?;
        let bash = value
            .get("toolName")
            .or_else(|| value.get("tool_name"))
            .and_then(Value::as_str)
            .is_none_or(|name| name == "bash");
        let exit_code = tool_exit_code(value.get("result")).or_else(|| {
            (failed && bash)
                .then_some(output.as_deref())
                .flatten()
                .and_then(bash_exit_trailer)
        });
        let images = tool_images(value.get("result"))?;
        let turn = self.live_turn()?;
        let state = match turn.tools.lookup_mut(&id) {
            ToolLookup::Present(state) => state,
            ToolLookup::Tombstoned => return Ok(vec![AdapterOutput::LateIgnored]),
            ToolLookup::Unknown => return Err(AdapterError::Correlation),
        };
        match state {
            Some(current)
                if (*current == ToolOutcome::Completed) == (outcome == ToolOutcome::Completed) =>
            {
                Ok(vec![AdapterOutput::DuplicateIgnored])
            }
            Some(_) => Err(AdapterError::TerminalConflict),
            slot @ None => {
                *slot = Some(outcome);
                turn.tools.mark_terminal(&id);
                let mut outputs = vec![AdapterOutput::ToolTerminal {
                    external_id: id,
                    outcome,
                    output,
                    exit_code,
                }];
                outputs.extend(images);
                Ok(outputs)
            }
        }
    }
}

fn required_tool_id(value: &Value) -> Result<String, AdapterError> {
    let field = value
        .get("toolCallId")
        .or_else(|| value.get("tool_call_id"))
        .or_else(|| value.get("id"));
    external_id(field)?.ok_or(AdapterError::Malformed)
}

pub(super) fn tool_text(result: Option<&Value>) -> Result<Option<String>, AdapterError> {
    let Some(result) = result else {
        return Ok(None);
    };
    let content = result
        .get("content")
        .and_then(Value::as_array)
        .ok_or(AdapterError::Malformed)?;
    let max_raw = sage_core::limits::LIMITS.wire.frame_bytes as usize;
    let mut text = String::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let part = block
            .get("text")
            .and_then(Value::as_str)
            .ok_or(AdapterError::Malformed)?;
        let remaining = max_raw.saturating_sub(text.len());
        if remaining == 0 {
            break;
        }
        if part.len() <= remaining {
            text.push_str(part);
        } else {
            let mut end = remaining;
            while end > 0 && !part.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(&part[..end]);
            break;
        }
    }
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(sage_acp_core::bounded_redacted_output(
        &text,
        MAX_TOOL_OUTPUT_BYTES,
    )))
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
            break;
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

pub(super) fn shell_command(name: &str, args: Option<&Value>) -> Option<String> {
    if !matches!(name, "bash" | "powershell") {
        return None;
    }
    args?
        .get("command")?
        .as_str()
        .filter(|command| {
            !command.trim().is_empty() && command.len() <= crate::bridge::files::MAX_COMMAND_BYTES
        })
        .map(str::to_owned)
}

pub(super) fn tool_detail(name: &str, args: Option<&Value>) -> Option<String> {
    let obj = args?.as_object()?;
    let pick_str = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('\0'))
    };
    let raw = match name {
        "grep" | "find" => pick_str("pattern")
            .or_else(|| pick_str("query"))
            .map(str::to_owned),
        "tool_search" => pick_str("query").map(str::to_owned),
        "codemode" => pick_str("code").map(str::to_owned),
        "ask_question" => pick_str("question")
            .or_else(|| {
                obj.get("questions")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|q| q.get("question").or_else(|| q.get("prompt")).or(Some(q)))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_owned),
        _ if name.starts_with("mcp__") || name.starts_with("mcp_") => {
            if obj.is_empty() {
                None
            } else {
                serde_json::to_string(obj).ok()
            }
        }
        _ => None,
    }?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(512);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(if end < trimmed.len() {
        format!("{}…", &trimmed[..end])
    } else {
        trimmed.to_owned()
    })
}

pub(super) fn tool_exit_code(result: Option<&Value>) -> Option<i32> {
    let result = result?;
    result
        .pointer("/structuredContent/exit_code")
        .or_else(|| result.pointer("/structuredContent/exitCode"))
        .or_else(|| result.pointer("/details/exitCode"))
        .or_else(|| result.pointer("/details/exit_code"))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
}

/// Pi's bash reports a non-zero exit only as its text's last line, `Command exited with code N`.
fn bash_exit_trailer(text: &str) -> Option<i32> {
    text.trim_end()
        .lines()
        .last()?
        .strip_prefix("Command exited with code ")?
        .parse()
        .ok()
}
