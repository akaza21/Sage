use serde_json::{Map, Value};

use sage_acp_protocol::{
    command_output::retain_command_output,
    contract::{BoundedVec, SafeText},
    declared_test::CommandActivity,
    intent::{NormalizedPayload, TextPhase, ToolCategory, ToolDetail, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;
use sage_images::admit::{ImageAdmitError, admit_image_data_url};

use super::super::state::MaterializedCommandItem;
use super::{
    IngressError, ResourceMapper,
    support::{
        command_cwd, command_exit_code, content, safe_text, sanitize, sanitized_command_line,
        sanitized_command_output, text, unsupported,
    },
};

type ItemNormalization = (NormalizedPayload, Option<ToolState>, Option<ItemLifecycle>);

mod file_change;
mod presentation;
mod runtime_rows;

pub(super) use file_change::{
    normalize as normalize_file_change, normalize_all as normalize_file_changes,
};
mod tool_kinds;

use tool_kinds::{dynamic_tool, explore_presentation, mcp_tool, read_path, web_search};

use presentation::{
    ToolPresentationInput, bounded_command_summary, bounded_label, bounded_summary,
    context_compaction, declared_tool_state, lenient_tool_state, normalize_image_data_url,
    rejected_image, terminal_lifecycle, tool_with_summary_status,
};

pub(super) fn normalize_materialized_command(
    command: &MaterializedCommandItem,
) -> Result<ItemNormalization, IngressError> {
    let (category, label) = explore_presentation(
        command.explore.as_ref(),
        command.activity,
        command.command.as_deref(),
        &command.locations,
    );
    let detail = execute_detail(category, command.display_command.as_deref());
    let (payload, tool_state, terminal) = tool_with_summary_status(ToolPresentationInput {
        category,
        label: &label,
        tool_state: command.status.to_tool_state(),
        input_summary: command
            .command
            .as_deref()
            .filter(|_| category != ToolCategory::Read || read_path(&command.locations).is_none())
            .map(bounded_command_summary),
        output_summary: command.output.clone(),
        locations: command.locations.clone(),
        command_activity: command.activity,
        execution: ToolExecution {
            cwd: command.cwd.clone(),
            exit_code: command.exit_code,
            detail,
            ..Default::default()
        },
    })?;
    Ok((payload, tool_state, terminal))
}

pub(super) fn normalize_item<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
    mapper: &M,
) -> Result<Option<ItemNormalization>, IngressError> {
    let kind = text(item, "type", 128)?;
    match kind {
        "userMessage" => Ok(None),
        "agentMessage" => {
            let cleaned = item
                .get("text")
                .and_then(Value::as_str)
                .map(|t| crate::runtime::snapshots::strip_browser_directives(t, false));
            let val = cleaned.as_deref().map(Value::from);
            let phase = match item.get("phase").and_then(Value::as_str) {
                Some("commentary") => Some(TextPhase::Commentary),
                Some("final_answer" | "finalAnswer") => Some(TextPhase::FinalAnswer),
                _ => None,
            };
            Ok(Some((
                NormalizedPayload::Text {
                    text: safe_text(val.as_ref().or_else(|| item.get("text")), 262_144, "text")?,
                    phase,
                },
                None,
                None,
            )))
        }
        "plan" => Ok(Some((
            NormalizedPayload::Plan {
                summary: safe_text(item.get("text"), 262_144, "plan")?,
            },
            None,
            None,
        ))),
        "reasoning" => reasoning(item),
        "commandExecution" => command_execution(item, lifecycle, mapper).map(Some),
        "mcpToolCall" => mcp_tool(item, lifecycle).map(Some),
        "contextCompaction" => context_compaction(item, lifecycle).map(Some),
        "dynamicToolCall" => dynamic_tool(item, lifecycle).map(Some),
        "webSearch" => web_search(item, lifecycle).map(Some),
        "collabAgentToolCall" | "subAgentActivity" => presentation::collaboration(item).map(Some),
        "fileChange" if !lifecycle.is_terminal() => Ok(None),
        "fileChange" => normalize_file_change(item, mapper, false).map(|(item, _)| Some(item)),
        "imageGeneration" => image_generation(item, mapper, lifecycle),
        "imageView" => image_view(item, mapper, lifecycle).map(Some),
        "enteredReviewMode" => runtime_rows::entered_review(item, lifecycle).map(Some),
        "exitedReviewMode" => runtime_rows::exited_review(item),
        "sleep" => runtime_rows::sleep(item, lifecycle).map(Some),
        "functionCallOutput" => runtime_rows::function_call_output(item, lifecycle).map(Some),
        "hookPrompt" => runtime_rows::hook_prompt(item, lifecycle).map(Some),
        other => other_item(item, other, lifecycle).map(Some),
    }
}

fn image_view<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let locations = item
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| is_well_formed_read_path(path))
        .map(|absolute| mapped_location(absolute, mapper))
        .map(|location| BoundedVec::new("imageViewLocations", vec![location]))
        .transpose()
        .map_err(content)?
        .unwrap_or_default();
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::ImageView,
        label: "Viewed an image",
        tool_state: lenient_tool_state(item, lifecycle),
        input_summary: None,
        output_summary: None,
        locations,
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution::default(),
    })
}

fn other_item(
    item: &Map<String, Value>,
    kind: &str,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let title = ["title", "name", "tool"]
        .into_iter()
        .find_map(|field| item.get(field).and_then(Value::as_str))
        .map(sanitize);
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::Other,
        label: &bounded_label(title.as_deref(), &sanitize(kind)),
        tool_state: lenient_tool_state(item, lifecycle),
        input_summary: serde_json::to_string(item)
            .ok()
            .as_deref()
            .and_then(bounded_summary),
        output_summary: None,
        locations: BoundedVec::default(),
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution::default(),
    })
}

fn reasoning(item: &Map<String, Value>) -> Result<Option<ItemNormalization>, IngressError> {
    let parts: Vec<&str> = item
        .get("summary")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("text").and_then(Value::as_str))
        })
        .collect();
    let duration_ms = match (
        item.get("startedAtMs").and_then(Value::as_u64),
        item.get("completedAtMs").and_then(Value::as_u64),
    ) {
        (Some(start), Some(end)) if end >= start => Some(end - start),
        _ => item.get("durationMs").and_then(Value::as_u64),
    };
    let joined = parts.join("\n\n");
    if joined.is_empty() && duration_ms.is_none() {
        return Ok(None);
    }
    if joined.len() > 262_144 {
        return Err(IngressError::Content);
    }
    Ok(Some((
        NormalizedPayload::ThoughtSummary {
            summary: SafeText::new("summary", sanitize(&joined)).map_err(content)?,
            duration_ms,
            estimated_tokens: None,
        },
        None,
        None,
    )))
}

fn command_execution<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
    mapper: &M,
) -> Result<ItemNormalization, IngressError> {
    let command = item
        .get("command")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && !value.contains('\0'))
        .map(sanitized_command_line)
        .transpose()?
        .filter(|value| !value.is_empty());
    let output = item
        .get("aggregatedOutput")
        .and_then(Value::as_str)
        .map(|value| {
            sanitized_command_output(value).and_then(|value| {
                retain_command_output(&value)
                    .and_then(|retained| retained.display_text())
                    .ok_or(IngressError::Content)
            })
        })
        .transpose()?;
    let locations = item
        .get("commandActions")
        .and_then(Value::as_array)
        .filter(|actions| actions.len() == 1)
        .and_then(|actions| actions[0].as_object())
        .filter(|action| action.get("type").and_then(Value::as_str) == Some("read"))
        .and_then(|action| action.get("path").and_then(Value::as_str))
        .filter(|path| is_well_formed_read_path(path))
        .map(|absolute| mapped_location(absolute, mapper))
        .map(|location| BoundedVec::new("commandLocations", vec![location]))
        .transpose()
        .map_err(content)?
        .unwrap_or_default();
    let explore = item
        .get("commandActions")
        .and_then(crate::state::command_explore::classify);
    let display_command = item
        .get("commandActions")
        .and_then(crate::state::command_explore::unwrapped_command)
        .and_then(|cmd| sanitized_command_line(cmd).ok())
        .filter(|cmd| !cmd.is_empty());
    let (category, label) = explore_presentation(
        explore.as_ref(),
        CommandActivity::Ordinary,
        command.as_deref(),
        &locations,
    );
    let detail = execute_detail(category, display_command.as_deref());
    tool_with_summary_status(ToolPresentationInput {
        category,
        label: &label,
        tool_state: declared_tool_state(item, lifecycle),
        input_summary: command
            .as_deref()
            .filter(|_| category != ToolCategory::Read || read_path(&locations).is_none())
            .map(bounded_command_summary),
        output_summary: output,
        locations,
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution {
            cwd: command_cwd(item, mapper),
            exit_code: command_exit_code(item),
            detail,
            ..Default::default()
        },
    })
}

fn execute_detail(
    category: ToolCategory,
    display_command: Option<&str>,
) -> Option<Box<ToolDetail>> {
    (category == ToolCategory::Execute)
        .then(|| {
            display_command
                .and_then(|cmd| SafeText::<2048>::new("displayCommand", cmd).ok())
                .map(|display_command| {
                    Box::new(ToolDetail::Execute {
                        display_command: Some(display_command),
                    })
                })
        })
        .flatten()
}

fn is_well_formed_read_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
        && !path.contains('\0')
}

fn mapped_location<M: ResourceMapper + ?Sized>(
    absolute: &str,
    mapper: &M,
) -> sage_acp_protocol::intent::SafeResourceLocation {
    match mapper.map_existing(absolute) {
        Ok(resource) => sage_acp_protocol::intent::SafeResourceLocation::Resource { resource },
        Err(reason) => sage_acp_protocol::intent::SafeResourceLocation::unavailable(reason),
    }
}

fn image_generation<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
    lifecycle: ItemLifecycle,
) -> Result<Option<ItemNormalization>, IngressError> {
    let has_failure = item.get("failure").is_some_and(|v| !v.is_null());
    let mapped_saved = item
        .get("savedPath")
        .and_then(Value::as_str)
        .filter(|path| is_well_formed_read_path(path))
        .map(|absolute| mapped_location(absolute, mapper));
    let has_usable_saved = matches!(
        mapped_saved,
        Some(sage_acp_protocol::intent::SafeResourceLocation::Resource { .. })
    );
    if !has_failure
        && !has_usable_saved
        && let Some(result) = item.get("result")
    {
        match result {
            Value::String(raw) if !raw.trim().is_empty() => {
                return match admit_image_data_url(&normalize_image_data_url(raw)) {
                    Ok(payload) => Ok(Some((
                        payload,
                        None,
                        lifecycle.is_terminal().then_some(ItemLifecycle::Completed),
                    ))),
                    Err(_) if !lifecycle.is_terminal() => Ok(None),
                    Err(reason) => rejected_image("imageGeneration", reason),
                };
            }
            Value::Null | Value::String(_) if !lifecycle.is_terminal() => return Ok(None),
            Value::Null | Value::String(_) => {
                if mapped_saved.is_none() {
                    return rejected_image("imageGeneration", ImageAdmitError::MissingBytes);
                }
            }
            _ if !lifecycle.is_terminal() => return Ok(None),
            _ => {
                if mapped_saved.is_none() {
                    return rejected_image("imageGeneration", ImageAdmitError::InvalidBase64);
                }
            }
        }
    }
    if mapped_saved.is_none() && !has_failure {
        return if !lifecycle.is_terminal() {
            Ok(None)
        } else {
            rejected_image("imageGeneration", ImageAdmitError::MissingBytes)
        };
    }
    let tool_state = if has_failure {
        ToolState::Failed
    } else {
        lenient_tool_state(item, lifecycle)
    };
    let locations = mapped_saved
        .map(|location| BoundedVec::new("imageGenLocations", vec![location]))
        .transpose()
        .map_err(content)?
        .unwrap_or_default();
    let input_summary = item
        .get("revisedPrompt")
        .and_then(Value::as_str)
        .map(sanitize)
        .as_deref()
        .and_then(bounded_summary);
    let output_summary = item
        .get("failure")
        .and_then(|failure| {
            failure
                .as_str()
                .or_else(|| failure.get("message").and_then(Value::as_str))
        })
        .map(sanitize)
        .as_deref()
        .and_then(bounded_summary);
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::ImageView,
        label: if tool_state == ToolState::Failed {
            "Image generation failed"
        } else if lifecycle.is_terminal() {
            "Generated an image"
        } else {
            "Generating an image"
        },
        tool_state,
        input_summary,
        output_summary,
        locations,
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution::default(),
    })
    .map(Some)
}
