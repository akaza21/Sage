use std::collections::BTreeMap;

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::super::{
    bridge::{BridgeChildEvent, ChildOutcome},
    tools::ToolSpec,
};
use super::diffs::DiffStore;
use super::{SdkTranslator, TurnIds, map_locations};
use sage_acp_core::ReplyStream;
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, ResourceMapper, sanitize_command_summary_with_roots,
};
use sage_acp_core::{
    normalized_label_text, normalized_text, sanitized_command_output, sanitized_content_output,
};

#[derive(Debug)]
struct ChildTool {
    category: ToolCategory,
    label: SafeText<512>,
    input_summary: Option<SafeText<65536>>,
    locations: BoundedVec<SafeResourceLocation, { sage_core::limits::COMMAND_RESOURCE_LIMIT }>,
}

#[derive(Debug)]
struct ChildRow {
    label: String,
    prompt: String,
    model: Option<String>,
    turn: Option<ExternalId>,
    tools: BTreeMap<String, ChildTool>,
}

#[derive(Debug, Default)]
pub(super) struct ChildTranslator {
    children: BTreeMap<String, ChildRow>,
}

fn clip_child_text(input: &str) -> &str {
    const MAX: usize = 262_144;
    if input.len() <= MAX {
        return input;
    }
    let mut end = MAX;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

impl SdkTranslator {
    pub(in crate::sdk) fn translate_child_event(
        &mut self,
        event: BridgeChildEvent,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        match event {
            BridgeChildEvent::Spawned {
                key,
                label,
                prompt,
                model,
            } => {
                self.close_thought(identity, out)?;
                let row = ChildRow {
                    label,
                    prompt,
                    model,
                    turn: identity.turn.map(|(t, _)| t.clone()),
                    tools: BTreeMap::new(),
                };
                out.push(child_thread_event(identity, &key, &row, "running")?);
                if !row.prompt.is_empty() {
                    let text = SafeText::new("text", row.prompt.as_str())
                        .map_err(|_| AdapterRuntimeError::Frame)?;
                    out.push(child_live(
                        &key,
                        "prompt",
                        Some(ChildTextRole::User),
                        ItemLifecycle::Completed,
                        None,
                        NormalizedPayload::Text { text },
                    )?);
                }
                self.children.children.insert(key, row);
            }
            BridgeChildEvent::Text { key, item_id, text } => {
                if !self.children.children.contains_key(&key) {
                    return Ok(());
                }
                let mut stream = ReplyStream::new(&text);
                let shown = stream.finished();
                let safe = normalized_text::<262_144>("text", clip_child_text(&shown))
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                out.push(child_live(
                    &key,
                    &item_id,
                    Some(ChildTextRole::Assistant),
                    ItemLifecycle::Streaming,
                    None,
                    NormalizedPayload::Text { text: safe },
                )?);
            }
            BridgeChildEvent::Thought { key, item_id, text } => {
                if !self.children.children.contains_key(&key) {
                    return Ok(());
                }
                let mut stream = ReplyStream::new(&text);
                let shown = stream.finished();
                let safe = normalized_text::<262_144>("thought", clip_child_text(&shown))
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                out.push(child_live(
                    &key,
                    &item_id,
                    None,
                    ItemLifecycle::Completed,
                    None,
                    NormalizedPayload::ThoughtSummary { summary: safe },
                )?);
            }
            BridgeChildEvent::ToolProgress { key, id, progress } => {
                let Some(row) = self.children.children.get(&key) else {
                    return Ok(());
                };
                let Some(tool) = row.tools.get(&id) else {
                    return Ok(());
                };
                let progress = SafeText::new("toolProgress", progress.as_str())
                    .ok()
                    .map(Box::new);
                out.push(child_live(
                    &key,
                    &id,
                    None,
                    ItemLifecycle::Streaming,
                    Some(ToolState::InProgress),
                    NormalizedPayload::ToolCall {
                        category: tool.category,
                        label: tool.label.clone(),
                        input_summary: tool.input_summary.clone(),
                        output_summary: None,
                        locations: tool.locations.clone(),
                        command_activity: Default::default(),
                        execution: ToolExecution {
                            progress,
                            ..ToolExecution::default()
                        },
                    },
                )?);
            }
            BridgeChildEvent::ToolStart {
                key,
                id,
                name,
                input,
            } => {
                let Some(row) = self.children.children.get_mut(&key) else {
                    return Ok(());
                };
                let spec = ToolSpec::from_call(&name, &input);
                let locations = map_locations(&spec.paths, resources)?;
                let diff_label = (!spec.diffs.is_empty())
                    .then(|| DiffStore::tool_label(&spec.diffs, resources))
                    .flatten();
                let label = match diff_label {
                    Some(label) => label,
                    None => safe_tool_label(&spec.label, &name)?,
                };
                let roots = resources.lexical_roots();
                let input_summary = spec
                    .command
                    .as_deref()
                    .and_then(|c| sanitize_command_summary_with_roots(c, &roots).ok())
                    .or_else(|| {
                        spec.web_search_query
                            .as_deref()
                            .and_then(|q| sanitize_command_summary_with_roots(q, &roots).ok())
                    });
                let payload = NormalizedPayload::ToolCall {
                    category: spec.category,
                    label: label.clone(),
                    input_summary: input_summary.clone(),
                    output_summary: None,
                    locations: locations.clone(),
                    command_activity: Default::default(),
                    execution: ToolExecution::default(),
                };
                row.tools.insert(
                    id.clone(),
                    ChildTool {
                        category: spec.category,
                        label,
                        input_summary,
                        locations,
                    },
                );
                out.push(child_live(
                    &key,
                    &id,
                    None,
                    ItemLifecycle::Streaming,
                    Some(ToolState::InProgress),
                    payload,
                )?);
            }
            BridgeChildEvent::ToolFinish {
                key,
                id,
                name: _,
                failed,
                text,
            } => {
                let Some(row) = self.children.children.get_mut(&key) else {
                    return Ok(());
                };
                let Some(tool) = row.tools.remove(&id) else {
                    return Ok(());
                };
                let output_summary = text.and_then(|t| {
                    let s = if tool.category == ToolCategory::Execute {
                        sanitized_command_output(&t).ok()?
                    } else {
                        sanitized_content_output(&t).ok()?
                    };
                    SafeText::new("toolOutput", s).ok()
                });
                out.push(child_live(
                    &key,
                    &id,
                    None,
                    ItemLifecycle::Completed,
                    Some(if failed {
                        ToolState::Failed
                    } else {
                        ToolState::Completed
                    }),
                    NormalizedPayload::ToolCall {
                        category: tool.category,
                        label: tool.label,
                        input_summary: tool.input_summary,
                        output_summary,
                        locations: tool.locations,
                        command_activity: Default::default(),
                        execution: ToolExecution::default(),
                    },
                )?);
            }
            BridgeChildEvent::Ended { key, outcome } => {
                let Some(row) = self.children.children.remove(&key) else {
                    return Ok(());
                };
                let (state, status) = match outcome {
                    ChildOutcome::Completed => ("completed", TurnState::Completed),
                    ChildOutcome::Failed => ("errored", TurnState::Failed),
                    ChildOutcome::Stopped => ("interrupted", TurnState::Interrupted),
                };
                let current_turn = identity.turn.map(|(t, _)| t);
                if row.turn.is_some() && current_turn == row.turn.as_ref() {
                    out.push(child_thread_event(identity, &key, &row, state)?);
                }
                let thread = ExternalId::new("childThreadId", key)
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                out.push(AdapterEvent::ChildTurnStatus {
                    child_thread_id: thread.clone(),
                    child_turn_id: thread,
                    status,
                });
            }
        }
        Ok(())
    }
}

fn child_thread_event(
    identity: &TurnIds<'_>,
    key: &str,
    row: &ChildRow,
    state: &str,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    let agent = SafeText::new("agentKey", key).map_err(|_| AdapterRuntimeError::Frame)?;
    let label = if row.label.is_empty() {
        "Subagent"
    } else {
        &row.label
    };
    let external = ExternalId::new("externalItemId", format!("agent:{key}"))
        .map_err(|_| AdapterRuntimeError::Frame)?;
    Ok(AdapterEvent::ChildThreadItem {
        id: identity.item_id(&external)?,
        lifecycle: if state == "running" {
            ItemLifecycle::Started
        } else {
            ItemLifecycle::Completed
        },
        payload: NormalizedPayload::Collaboration {
            label: SafeText::new("label", "Subagent").map_err(|_| AdapterRuntimeError::Frame)?,
            message: (!row.prompt.is_empty())
                .then(|| SafeText::new("message", row.prompt.as_str()))
                .transpose()
                .map_err(|_| AdapterRuntimeError::Frame)?,
            receiver_labels: BoundedVec::new(
                "receiverLabels",
                vec![
                    SafeText::new("receiverLabel", label)
                        .map_err(|_| AdapterRuntimeError::Frame)?,
                ],
            )
            .map_err(|_| AdapterRuntimeError::Frame)?,
            operation: Some(
                SafeText::new("operation", "spawnAgent").map_err(|_| AdapterRuntimeError::Frame)?,
            ),
            agent_key: None,
            agent_keys: BoundedVec::new("agentKeys", vec![agent.clone()])
                .map_err(|_| AdapterRuntimeError::Frame)?,
            agent_states: BoundedVec::new(
                "agentStates",
                vec![(
                    agent,
                    SafeText::new("agentState", state).map_err(|_| AdapterRuntimeError::Frame)?,
                )],
            )
            .map_err(|_| AdapterRuntimeError::Frame)?,
            model: row
                .model
                .as_deref()
                .map(|m| SafeText::new("model", m))
                .transpose()
                .map_err(|_| AdapterRuntimeError::Frame)?,
            reasoning_effort: None,
        },
        child_thread_id: ExternalId::new("childThreadId", key)
            .map_err(|_| AdapterRuntimeError::Frame)?,
    })
}

fn safe_tool_label(spec_label: &str, raw_name: &str) -> Result<SafeText<512>, AdapterRuntimeError> {
    for candidate in [spec_label, raw_name] {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(label) = normalized_label_text::<512>("toolLabel", trimmed)
            .ok()
            .filter(|label| !label.as_str().trim().is_empty())
        {
            return Ok(label);
        }
    }
    SafeText::new("toolLabel", "Tool").map_err(|_| AdapterRuntimeError::Frame)
}

fn child_live(
    thread_key: &str,
    item_key: &str,
    role: Option<ChildTextRole>,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    let thread =
        ExternalId::new("childThreadId", thread_key).map_err(|_| AdapterRuntimeError::Frame)?;
    let item_id =
        ExternalId::new("childItemId", item_key).map_err(|_| AdapterRuntimeError::Frame)?;
    Ok(AdapterEvent::ChildLiveItem {
        child_thread_id: thread.clone(),
        child_turn_id: thread,
        item_id,
        role,
        lifecycle,
        tool_state,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::safe_tool_label;

    #[test]
    fn safe_tool_label_never_panics_on_hostile_wire_tool_names() {
        let oversized = "x".repeat(2048);
        let label = safe_tool_label("\0\x07\n", &oversized).expect("clipped label");
        assert!(label.as_str().len() <= 512);
        assert!(!label.as_str().is_empty());

        let fallback = safe_tool_label("   ", "\0\x01\x1b").expect("fixed fallback");
        assert_eq!(fallback.as_str(), "Tool");
    }
}
