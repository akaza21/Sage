use std::collections::BTreeMap;

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::super::{
    bridge::{ChildEvent, ChildOutcome},
    tools::ToolSpec,
};
use super::{SdkTranslator, TrackedTool, Turn, progress::tool_output, turn_scoped_key};
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, OrAdapterError, ReplyStream, normalized_text,
};
use sage_core::text::clip_utf8;

const CHILD_TEXT_BYTES: usize = 262_144;

#[derive(Debug)]
pub(super) struct ChildRow {
    label: String,
    prompt: String,
    model: Option<String>,
    turn: Option<ExternalId>,
    tools: BTreeMap<String, TrackedTool>,
}

fn child_text(text: &str) -> Result<SafeText<CHILD_TEXT_BYTES>, AdapterRuntimeError> {
    let shown = ReplyStream::new(text).finished();
    normalized_text("text", clip_utf8(&shown, CHILD_TEXT_BYTES)).or_frame()
}

impl SdkTranslator {
    pub(in crate::sdk) fn translate_child_event(
        &mut self,
        key: &str,
        event: ChildEvent,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        if let ChildEvent::Spawned {
            label,
            prompt,
            model,
        } = event
        {
            self.close_thought(turn)?;
            let row = ChildRow {
                label,
                prompt,
                model,
                turn: turn.id.turn_id.clone(),
                tools: BTreeMap::new(),
            };
            turn.out
                .push(child_thread_event(turn, key, &row, "running")?);
            if !row.prompt.is_empty() {
                let text = SafeText::new("text", row.prompt.as_str()).or_frame()?;
                let prompt = NormalizedPayload::Text { text, phase: None };
                let (role, done) = (Some(ChildTextRole::User), ItemLifecycle::Completed);
                turn.out
                    .push(child_live(key, "prompt", role, done, None, prompt)?);
            }
            self.children.insert(key.to_owned(), row);
            return Ok(());
        }
        let Some(row) = self.children.get_mut(key) else {
            return Ok(());
        };
        let live = match event {
            ChildEvent::Spawned { .. } => return Ok(()),
            ChildEvent::Text { item_id, text } => {
                let text = child_text(&text)?;
                let said = NormalizedPayload::Text { text, phase: None };
                let role = Some(ChildTextRole::Assistant);
                child_live(key, &item_id, role, ItemLifecycle::Streaming, None, said)
            }
            ChildEvent::Thought { item_id, text } => {
                let thought = NormalizedPayload::ThoughtSummary {
                    summary: child_text(&text)?,
                    duration_ms: None,
                    estimated_tokens: None,
                };
                child_live(key, &item_id, None, ItemLifecycle::Completed, None, thought)
            }
            ChildEvent::ToolStart { id, name, input } => {
                let spec = ToolSpec::from_call(&name, &input);
                let tool = TrackedTool::new(turn_scoped_key(&id, None)?, &spec, turn.resources)?;
                let started = child_tool(key, &id, ItemLifecycle::Streaming, &tool);
                row.tools.insert(id, tool);
                started
            }
            ChildEvent::ToolProgress { id, progress } => {
                let Some(tool) = row.tools.get_mut(&id) else {
                    return Ok(());
                };
                tool.execution = ToolExecution {
                    progress: SafeText::new("toolProgress", progress).ok().map(Box::new),
                    ..ToolExecution::default()
                };
                child_tool(key, &id, ItemLifecycle::Streaming, tool)
            }
            ChildEvent::ToolFinish { id, failed, text } => {
                let Some(mut tool) = row.tools.remove(&id) else {
                    return Ok(());
                };
                tool.state = if failed {
                    ToolState::Failed
                } else {
                    ToolState::Completed
                };
                tool.output_summary = text
                    .and_then(|text| tool_output(tool.category, &text))
                    .and_then(|text| SafeText::new("toolOutput", text).ok());
                tool.execution = ToolExecution::default();
                child_tool(key, &id, ItemLifecycle::Completed, &tool)
            }
            ChildEvent::Ended(outcome) => {
                let (state, status) = match outcome {
                    ChildOutcome::Completed => ("completed", TurnState::Completed),
                    ChildOutcome::Failed => ("errored", TurnState::Failed),
                    ChildOutcome::Stopped => ("interrupted", TurnState::Interrupted),
                };
                if row.turn.is_some() && turn.id.turn_id == row.turn {
                    turn.out.push(child_thread_event(turn, key, row, state)?);
                }
                self.children.remove(key);
                let thread = ExternalId::new("childThreadId", key).or_frame()?;
                Ok(AdapterEvent::ChildTurnStatus {
                    child_thread_id: thread.clone(),
                    child_turn_id: thread,
                    status,
                })
            }
        };
        turn.out.push(live?);
        Ok(())
    }
}

fn child_tool(
    key: &str,
    id: &str,
    lifecycle: ItemLifecycle,
    tool: &TrackedTool,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    child_live(key, id, None, lifecycle, Some(tool.state), tool.payload())
}

fn child_thread_event(
    turn: &Turn<'_>,
    key: &str,
    row: &ChildRow,
    state: &str,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    let agent = SafeText::new("agentKey", key).or_frame()?;
    let label = if row.label.is_empty() {
        "Subagent"
    } else {
        &row.label
    };
    let external = ExternalId::new("externalItemId", format!("agent:{key}")).or_frame()?;
    Ok(AdapterEvent::ChildThreadItem {
        id: turn.item_id(&external)?,
        lifecycle: if state == "running" {
            ItemLifecycle::Started
        } else {
            ItemLifecycle::Completed
        },
        payload: NormalizedPayload::Collaboration {
            label: SafeText::new("label", "Subagent").or_frame()?,
            message: (!row.prompt.is_empty())
                .then(|| SafeText::new("message", row.prompt.as_str()))
                .transpose()
                .or_frame()?,
            receiver_labels: BoundedVec::new(
                "receiverLabels",
                vec![SafeText::new("receiverLabel", label).or_frame()?],
            )
            .or_frame()?,
            operation: Some(SafeText::new("operation", "spawnAgent").or_frame()?),
            agent_key: None,
            agent_keys: BoundedVec::new("agentKeys", vec![agent.clone()]).or_frame()?,
            agent_states: BoundedVec::new(
                "agentStates",
                vec![(agent, SafeText::new("agentState", state).or_frame()?)],
            )
            .or_frame()?,
            model: row
                .model
                .as_deref()
                .map(|m| SafeText::new("model", m))
                .transpose()
                .or_frame()?,
            reasoning_effort: None,
        },
        child_thread_id: ExternalId::new("childThreadId", key).or_frame()?,
    })
}

fn child_live(
    thread_key: &str,
    item_key: &str,
    role: Option<ChildTextRole>,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
    payload: NormalizedPayload,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    let thread = ExternalId::new("childThreadId", thread_key).or_frame()?;
    let item_id = ExternalId::new("childItemId", item_key).or_frame()?;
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
