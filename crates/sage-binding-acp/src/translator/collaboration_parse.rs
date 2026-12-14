use serde_json::{Map, Value};

use sage_acp_core::normalized_label_text;
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState},
};

use super::decode::lifecycle_for_tool;
use super::{AdapterEvent, TranslationError};

#[derive(Debug, Clone)]
pub(super) struct CollaborationTrack {
    pub(super) state: ToolState,
    pub(super) label: SafeText<512>,
    pub(super) message: Option<SafeText<16384>>,
    pub(super) model: Option<SafeText<256>>,
    pub(super) async_launched: bool,
}

pub(super) struct CollaborationInput {
    pub(super) label: Option<SafeText<512>>,
    pub(super) message: Option<SafeText<16384>>,
    pub(super) model: Option<SafeText<256>>,
}

pub(super) fn has_structural_subagent_shape(update: &Map<String, Value>) -> bool {
    if update
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| matches!(name, "invoke_subagent" | "Task" | "Agent" | "task"))
    {
        return true;
    }
    if matches!(
        update.get("kind").and_then(Value::as_str),
        None | Some("other") | Some("subagent") | Some("think")
    ) && update
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("task"))
    {
        return true;
    }
    let Some(input) = update.get("rawInput").and_then(Value::as_object) else {
        return false;
    };
    let has = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .is_some_and(|v| !v.trim().is_empty())
    };
    has(&["Prompt", "prompt"]) && has(&["Role", "role", "TypeName", "subagent_type", "description"])
}

pub(super) fn output_model_id(update: &Map<String, Value>) -> Option<&str> {
    let raw_output = update.get("rawOutput")?.as_object()?;
    let meta = raw_output.get("metadata")?.as_object()?;
    let model = meta.get("model")?;
    model
        .as_str()
        .or_else(|| model.get("modelID").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn parse_collaboration_input(
    update: &Map<String, Value>,
) -> Result<Option<CollaborationInput>, TranslationError> {
    if !matches!(
        update.get("kind").and_then(Value::as_str),
        None | Some("other") | Some("subagent") | Some("think")
    ) || !has_structural_subagent_shape(update)
    {
        return Ok(None);
    }
    let input = update.get("rawInput").and_then(Value::as_object);
    let pick = |keys: &[&str]| -> Option<&str> {
        let map = input?;
        keys.iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    let raw_label = pick(&[
        "Role",
        "role",
        "description",
        "Description",
        "TypeName",
        "subagent_type",
    ])
    .or_else(|| {
        update
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| {
                !t.is_empty()
                    && !matches!(
                        *t,
                        "Run invoke_subagent"
                            | "Run Task"
                            | "Run Agent"
                            | "invoke_subagent"
                            | "task"
                            | "Task"
                    )
            })
    });
    let raw_prompt = pick(&["Prompt", "prompt"]);
    let raw_model = pick(&["Model", "model"]).or_else(|| output_model_id(update));
    Ok(Some(CollaborationInput {
        label: raw_label
            .map(|text| normalized_label_text::<512>("label", &text.replace('\0', "")))
            .transpose()?,
        message: raw_prompt
            .map(|text| normalized_label_text::<16384>("message", &text.replace('\0', "")))
            .transpose()?,
        model: raw_model
            .map(|text| normalized_label_text::<256>("model", &text.replace('\0', "")))
            .transpose()?,
    }))
}

pub(super) fn child_key(id: &ExternalId, suffix: &str) -> Result<ExternalId, TranslationError> {
    let base = id.as_str();
    let max_base = 512 - suffix.len() - 1;
    let prefix = &base[..base.len().min(max_base)];
    Ok(RequiredText::new(
        "externalItemId",
        format!("{prefix}:{suffix}"),
    )?)
}

pub(super) fn collaboration_event(
    id: &ExternalId,
    track: &CollaborationTrack,
) -> Result<AdapterEvent, TranslationError> {
    let agent_state = if track.async_launched {
        "running"
    } else {
        match track.state {
            ToolState::Pending | ToolState::InProgress | ToolState::WaitingForApproval => "running",
            ToolState::Completed => "completed",
            ToolState::Failed => "errored",
            ToolState::Cancelled | ToolState::Declined => "interrupted",
        }
    };
    let agent = SafeText::new("agentKey", id.as_str())?;
    Ok(AdapterEvent::ChildThreadItem {
        external_key: id.clone(),
        lifecycle: if track.async_launched {
            ItemLifecycle::Streaming
        } else {
            lifecycle_for_tool(track.state)
        },
        child_thread_id: id.clone(),
        payload: NormalizedPayload::Collaboration {
            label: SafeText::new("label", "Subagent")?,
            message: track.message.clone(),
            receiver_labels: BoundedVec::new("receiverLabels", vec![track.label.clone()])?,
            operation: Some(SafeText::new("operation", "spawnAgent")?),
            agent_key: None,
            agent_keys: BoundedVec::new("agentKeys", vec![agent.clone()])?,
            agent_states: BoundedVec::new(
                "agentStates",
                vec![(agent, SafeText::new("agentState", agent_state)?)],
            )?,
            model: track.model.clone(),
            reasoning_effort: None,
        },
    })
}
