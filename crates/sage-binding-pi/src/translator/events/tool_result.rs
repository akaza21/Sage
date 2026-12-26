use serde_json::Value;

use super::{Outputs, only};
use crate::{
    decode::{bounded_string, external_id, first_field},
    protocol::{AdapterError, AdapterOutput},
    translator::PiTranslator,
};
use sage_acp_core::{MessageFields, ToolInsertOutcome, ToolLookup};
use sage_acp_protocol::lifecycle::ToolState;
use sage_core::{limits::LIMITS, text::clip_utf8};

const MAX_TOOL_OUTPUT_BYTES: usize = 65_536;
const IMAGES_PER_TOOL: usize = 4;

const TOOL_NAME: [&str; 2] = ["toolName", "tool_name"];

impl PiTranslator {
    pub(super) fn tool_start(&mut self, value: &Value) -> Outputs {
        let external_id = required_tool_id(value)?;
        let name =
            bounded_string(first_field(value, &TOOL_NAME), 128)?.ok_or(AdapterError::Malformed)?;
        if name != "read" && !self.bridge_tools {
            self.live_turn()?.authority_denied = true;
            return only(AdapterOutput::AuthorityBlocked {
                external_id,
                tool: name,
            });
        }
        let args = &value["args"];
        let names_a_file = matches!(
            name.as_str(),
            "read" | "write" | "edit" | "grep" | "find" | "ls"
        );
        let path = args.text("path").filter(|path| {
            names_a_file
                && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !path.contains('\0')
        });
        let input = tool_input(&name, args);
        let tools = &mut self.live_turn()?.tools.0;
        match tools.lookup(&external_id) {
            ToolLookup::Present(_) => return only(AdapterOutput::DuplicateIgnored),
            ToolLookup::Tombstoned => return only(AdapterOutput::LateIgnored),
            ToolLookup::Unknown => {}
        }
        if matches!(
            tools.insert(external_id.clone(), None),
            ToolInsertOutcome::ActiveCapReached
        ) {
            return only(AdapterOutput::LateIgnored);
        }
        only(AdapterOutput::ToolStarted {
            external_id,
            path: path.map(str::to_owned),
            input,
            name,
        })
    }

    pub(super) fn tool_update(&mut self, value: &Value) -> Outputs {
        let external_id = required_tool_id(value)?;
        match self.live_turn()?.tools.0.lookup(&external_id) {
            ToolLookup::Present(None) => {}
            ToolLookup::Present(_) | ToolLookup::Tombstoned => {
                return only(AdapterOutput::LateIgnored);
            }
            ToolLookup::Unknown => return Err(AdapterError::Correlation),
        }
        let output = tool_text(first_field(value, &["partialResult", "partial_result"]))?;
        only(AdapterOutput::ToolUpdated {
            external_id,
            output,
        })
    }

    pub(super) fn tool_end(&mut self, value: &Value) -> Outputs {
        let external_id = required_tool_id(value)?;
        let failed = first_field(value, &["isError", "is_error"])
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let outcome = match (failed, self.live_turn()?.lifecycle.stopping()) {
            (false, _) => ToolState::Completed,
            (true, true) => ToolState::Cancelled,
            (true, false) => ToolState::Failed,
        };
        let result = value.get("result");
        let output = tool_text(result)?;
        let bash = first_field(value, &TOOL_NAME)
            .and_then(Value::as_str)
            .is_none_or(|name| name == "bash");
        let exit_code = tool_exit_code(result).or_else(|| {
            let shown = output.as_deref().filter(|_| failed && bash);
            shown.and_then(bash_exit_trailer)
        });
        let images = tool_images(result)?;
        let tools = &mut self.live_turn()?.tools.0;
        let state = match tools.lookup_mut(&external_id) {
            ToolLookup::Present(state) => state,
            ToolLookup::Tombstoned => return only(AdapterOutput::LateIgnored),
            ToolLookup::Unknown => return Err(AdapterError::Correlation),
        };
        if let Some(settled) = *state {
            return if (settled == ToolState::Completed) == (outcome == ToolState::Completed) {
                only(AdapterOutput::DuplicateIgnored)
            } else {
                Err(AdapterError::TerminalConflict)
            };
        }
        *state = Some(outcome);
        tools.mark_terminal(&external_id);
        let ended = AdapterOutput::ToolTerminal {
            external_id,
            outcome,
            output,
            exit_code,
        };
        Ok(std::iter::once(ended).chain(images).collect())
    }
}

fn required_tool_id(value: &Value) -> Result<String, AdapterError> {
    external_id(first_field(value, &["toolCallId", "tool_call_id", "id"]))?
        .ok_or(AdapterError::Malformed)
}

fn blocks<'a>(
    result: Option<&'a Value>,
    kind: &'static str,
) -> Result<impl Iterator<Item = &'a Value>, AdapterError> {
    let content = result.map(|result| result.list("content").ok_or(AdapterError::Malformed));
    let content = content.transpose()?.map(Vec::as_slice).unwrap_or_default();
    Ok(content
        .iter()
        .filter(move |block| block.text("type") == Some(kind)))
}

fn tool_text(result: Option<&Value>) -> Result<Option<String>, AdapterError> {
    let mut text = String::new();
    for block in blocks(result, "text")? {
        let part = block.text("text").ok_or(AdapterError::Malformed)?;
        let room = (LIMITS.wire.frame_bytes as usize).saturating_sub(text.len());
        let kept = clip_utf8(part, room);
        text.push_str(kept);
        if kept.len() < part.len() {
            break;
        }
    }
    Ok((!text.is_empty())
        .then(|| sage_acp_core::bounded_redacted_output(&text, MAX_TOOL_OUTPUT_BYTES)))
}

fn tool_images(result: Option<&Value>) -> Result<Vec<AdapterOutput>, AdapterError> {
    blocks(result, "image")?
        .take(IMAGES_PER_TOOL)
        .map(|block| {
            let media_type = block.text("mimeType").ok_or(AdapterError::Malformed)?;
            let data = block.text("data").ok_or(AdapterError::Malformed)?;
            Ok(
                if media_type.len() > 64 || data.len() > sage_acp_protocol::intent::IMAGE_BASE64_MAX
                {
                    AdapterOutput::Unsupported {
                        kind: "pi_image_oversize".into(),
                    }
                } else {
                    AdapterOutput::Image {
                        media_type: media_type.to_owned(),
                        data: data.to_owned(),
                    }
                },
            )
        })
        .collect()
}

fn tool_input(name: &str, args: &Value) -> Option<String> {
    let shown = |text: &str| !text.is_empty() && !text.contains('\0');
    let named = |key: &str| args.text(key).map(str::trim).filter(|text| shown(text));
    let raw = match name {
        "bash" | "powershell" => {
            return args
                .text("command")
                .filter(|command| {
                    !command.trim().is_empty()
                        && command.len() <= crate::bridge::files::MAX_COMMAND_BYTES
                })
                .map(str::to_owned);
        }
        "grep" | "find" => named("pattern").or_else(|| named("query")),
        "tool_search" => named("query"),
        "codemode" => named("code"),
        "ask_question" => named("question").or_else(|| {
            let first = args.list("questions")?.first()?;
            let asked = first_field(first, &["question", "prompt"]).unwrap_or(first);
            asked
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
        }),
        _ if name.starts_with("mcp__") => {
            let given = args.as_object().filter(|given| !given.is_empty())?;
            return sage_acp_core::compact_text(&serde_json::to_string(given).ok()?);
        }
        _ => None,
    }?;
    sage_acp_core::compact_text(raw)
}

fn tool_exit_code(result: Option<&Value>) -> Option<i32> {
    let code = [
        "/structuredContent/exit_code",
        "/structuredContent/exitCode",
        "/details/exitCode",
        "/details/exit_code",
    ]
    .iter()
    .find_map(|place| result?.pointer(place))?;
    i32::try_from(code.as_i64()?).ok()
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
