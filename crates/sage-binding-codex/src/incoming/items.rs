use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    command_output::retain_command_output,
    contract::SafeText,
    intent::{
        NormalizedPayload, SafeResourceLocation, TextPhase, ToolCategory, ToolDetail, ToolExecution,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_images::admit::{ImageAdmitError, admit_image_data_url};

use super::{
    IngressError, ResourceMapper,
    support::{
        command_exit_code, is_path, mapped_path, safe_text, sanitize,
        sanitized_command_line_with_roots, sanitized_command_output, text,
    },
};
use crate::state::{CommandSnapshot, command_explore};

type ItemNormalization = (NormalizedPayload, Option<ToolState>, Option<ItemLifecycle>);

mod file_change;
mod presentation;
mod runtime_rows;

pub(super) use file_change::normalize_all as normalize_file_changes;
mod tool_kinds;

use tool_kinds::{dynamic_tool, explore_presentation, mcp_tool, read_path, web_search};

pub(crate) use presentation::parse_tool_state;
use presentation::{
    ToolRow, bounded_command_summary, bounded_label, bounded_summary, declared_tool_state,
    lenient_tool_state, normalize_image_data_url, one_location, rejected_image, terminal_lifecycle,
};

pub(super) fn command_row(
    command: &CommandSnapshot,
    tool_state: ToolState,
    output_summary: Option<String>,
) -> Result<ItemNormalization, IngressError> {
    let locations = one_location(command.location.clone())?;
    let raw = command.command.as_deref();
    let (category, label) =
        explore_presentation(command.explore.as_ref(), command.activity, raw, &locations);
    let detail = command
        .display_command
        .as_deref()
        .filter(|shown| category == ToolCategory::Execute && raw != Some(*shown))
        .and_then(|shown| SafeText::new("displayCommand", shown).ok())
        .map(|shown| {
            Box::new(ToolDetail::Execute {
                display_command: Some(shown),
            })
        });
    ToolRow {
        input_summary: raw
            .filter(|_| category != ToolCategory::Read || read_path(&locations).is_none())
            .map(bounded_command_summary),
        output_summary,
        locations,
        command_activity: command.activity,
        execution: ToolExecution {
            cwd: command.cwd.clone(),
            exit_code: command.exit_code,
            detail,
            ..Default::default()
        },
        ..ToolRow::new(category, &label, tool_state)
    }
    .build()
}

fn plain(payload: NormalizedPayload) -> Result<Option<ItemNormalization>, IngressError> {
    Ok(Some((payload, None, None)))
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
                .text("text")
                .map(|t| crate::runtime::snapshots::strip_browser_directives(t, false));
            let val = cleaned.as_deref().map(Value::from);
            let phase = match item.text("phase") {
                Some("commentary") => Some(TextPhase::Commentary),
                Some("final_answer" | "finalAnswer") => Some(TextPhase::FinalAnswer),
                _ => None,
            };
            plain(NormalizedPayload::Text {
                text: safe_text(val.as_ref().or_else(|| item.get("text")), 262_144, "text")?,
                phase,
            })
        }
        "plan" => plain(NormalizedPayload::Plan {
            summary: safe_text(item.get("text"), 262_144, "plan")?,
        }),
        "reasoning" => reasoning(item),
        "commandExecution" => command_execution(item, lifecycle, mapper).map(Some),
        "mcpToolCall" => mcp_tool(item, lifecycle).map(Some),
        "contextCompaction" => Ok(Some((
            NormalizedPayload::CompactionNotice,
            None,
            Some(ItemLifecycle::Completed),
        ))),
        "dynamicToolCall" => dynamic_tool(item, lifecycle).map(Some),
        "webSearch" => web_search(item, lifecycle).map(Some),
        "collabAgentToolCall" | "subAgentActivity" => presentation::collaboration(item).map(Some),
        "fileChange" if !lifecycle.is_terminal() => Ok(None),
        "fileChange" => file_change::normalize(item, mapper).map(Some),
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
    ToolRow {
        locations: one_location(mapped_path(item.text("path"), mapper))?,
        ..ToolRow::new(
            ToolCategory::ImageView,
            "Viewed an image",
            lenient_tool_state(item, lifecycle),
        )
    }
    .build()
}

fn other_item(
    item: &Map<String, Value>,
    kind: &str,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let title = ["title", "name", "tool"]
        .into_iter()
        .find_map(|field| item.text(field))
        .map(sanitize);
    let label = bounded_label(title.as_deref(), &sanitize(kind));
    ToolRow {
        input_summary: serde_json::to_string(item)
            .ok()
            .as_deref()
            .and_then(bounded_summary),
        ..ToolRow::new(
            ToolCategory::Other,
            &label,
            lenient_tool_state(item, lifecycle),
        )
    }
    .build()
}

fn reasoning(item: &Map<String, Value>) -> Result<Option<ItemNormalization>, IngressError> {
    let parts: Vec<&str> = item
        .list("summary")
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_str().or_else(|| entry.text("text")))
        .collect();
    let duration_ms = match (item.number("startedAtMs"), item.number("completedAtMs")) {
        (Some(start), Some(end)) if end >= start => Some(end - start),
        _ => item.number("durationMs"),
    };
    let joined = parts.join("\n\n");
    if joined.is_empty() && duration_ms.is_none() {
        return Ok(None);
    }
    if joined.len() > 262_144 {
        return Err(IngressError::Content);
    }
    plain(NormalizedPayload::ThoughtSummary {
        summary: SafeText::new("summary", sanitize(&joined))?,
        duration_ms,
        estimated_tokens: None,
    })
}

fn command_execution<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
    mapper: &M,
) -> Result<ItemNormalization, IngressError> {
    let roots = mapper.lexical_roots();
    let command = item
        .text("command")
        .filter(|value| !value.is_empty() && !value.contains('\0'))
        .map(|value| sanitized_command_line_with_roots(value, &roots))
        .transpose()?
        .filter(|value| !value.is_empty());
    let output = item
        .text("aggregatedOutput")
        .map(|value| {
            sanitized_command_output(value).and_then(|value| {
                retain_command_output(&value)
                    .and_then(|retained| retained.display_text())
                    .ok_or(IngressError::Content)
            })
        })
        .transpose()?;
    let actions = item.get("commandActions");
    let read = item
        .list("commandActions")
        .filter(|actions| actions.len() == 1)
        .and_then(|actions| actions[0].as_object())
        .filter(|action| action.text("type") == Some("read"));
    let snapshot = CommandSnapshot {
        location: mapped_path(read.and_then(|action| action.text("path")), mapper),
        explore: actions.and_then(command_explore::classify),
        display_command: command_explore::shown_command(item, &roots),
        cwd: mapped_path(item.text("cwd"), mapper),
        exit_code: command_exit_code(item),
        command,
        ..Default::default()
    };
    command_row(&snapshot, declared_tool_state(item, lifecycle), output)
}

fn image_generation<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
    lifecycle: ItemLifecycle,
) -> Result<Option<ItemNormalization>, IngressError> {
    let failure = item.get("failure").filter(|failure| !failure.is_null());
    let saved = mapped_path(item.text("savedPath"), mapper);
    if failure.is_none() && !matches!(saved, Some(SafeResourceLocation::Resource { .. })) {
        let refused = match item.get("result") {
            Some(Value::String(raw)) if !raw.trim().is_empty() => {
                match admit_image_data_url(&normalize_image_data_url(raw)) {
                    Ok(payload) => {
                        let done = lifecycle.is_terminal().then_some(ItemLifecycle::Completed);
                        return Ok(Some((payload, None, done)));
                    }
                    Err(reason) => Some(reason),
                }
            }
            None if saved.is_some() => None,
            Some(_) if saved.is_some() && lifecycle.is_terminal() => None,
            None | Some(Value::Null | Value::String(_)) => Some(ImageAdmitError::MissingBytes),
            Some(_) => Some(ImageAdmitError::InvalidBase64),
        };
        match refused {
            Some(_) if !lifecycle.is_terminal() => return Ok(None),
            Some(reason) => return rejected_image(reason),
            None => {}
        }
    }
    let (label, tool_state) = match (failure, lenient_tool_state(item, lifecycle)) {
        (Some(_), _) | (None, ToolState::Failed) => ("Image generation failed", ToolState::Failed),
        (None, state) if lifecycle.is_terminal() => ("Generated an image", state),
        (None, state) => ("Generating an image", state),
    };
    let summary = |text: &str| bounded_summary(&sanitize(text));
    ToolRow {
        input_summary: item.text("revisedPrompt").and_then(summary),
        output_summary: failure
            .and_then(|failure| failure.as_str().or_else(|| failure.text("message")))
            .and_then(summary),
        locations: one_location(saved)?,
        ..ToolRow::new(ToolCategory::ImageView, label, tool_state)
    }
    .build()
    .map(Some)
}
