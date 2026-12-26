use sage_acp_core::{MessageFields, normalized_label_text};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::text::clip_utf8;

use super::decode::{filled, first_string, lifecycle_for_tool};
use super::events::item_key;
use super::{AdapterEvent, Fields, TranslationError};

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

fn may_be_subagent(update: &Fields) -> bool {
    matches!(
        update.text("kind"),
        None | Some("other" | "subagent" | "think")
    )
}

pub(super) fn has_structural_subagent_shape(update: &Fields) -> bool {
    let named = matches!(
        update.text("name"),
        Some("invoke_subagent" | "Task" | "Agent" | "task")
    );
    let titled = update
        .text("title")
        .is_some_and(|title| title.trim().eq_ignore_ascii_case("task"));
    if named || (titled && may_be_subagent(update)) {
        return true;
    }
    let states = |keys: &[&str]| {
        let input = update.object("rawInput");
        input.and_then(|input| filled(first_string(input, keys)?))
    };
    states(&["Prompt", "prompt"]).is_some()
        && states(&["Role", "role", "TypeName", "subagent_type", "description"]).is_some()
}

pub(super) fn output_model_id(update: &Fields) -> Option<&str> {
    let model = update.get("rawOutput")?.object("metadata")?.get("model")?;
    filled(model.as_str().or_else(|| model.text("modelID"))?)
}

fn label<const N: usize>(
    field: &'static str,
    raw: Option<&str>,
) -> Result<Option<SafeText<N>>, TranslationError> {
    Ok(raw
        .map(|text| normalized_label_text(field, &text.replace('\0', "")))
        .transpose()?)
}

pub(super) fn parse_collaboration_input(
    update: &Fields,
) -> Result<Option<CollaborationInput>, TranslationError> {
    if !may_be_subagent(update) || !has_structural_subagent_shape(update) {
        return Ok(None);
    }
    let input = update.object("rawInput");
    let pick = |keys: &[&str]| filled(first_string(input?, keys)?);
    let role = pick(&[
        "Role",
        "role",
        "description",
        "Description",
        "TypeName",
        "subagent_type",
    ])
    .or_else(|| {
        filled(update.text("title")?).filter(|title| {
            !matches!(
                *title,
                "Run invoke_subagent"
                    | "Run Task"
                    | "Run Agent"
                    | "invoke_subagent"
                    | "task"
                    | "Task"
            )
        })
    });
    let model = pick(&["Model", "model"]).or_else(|| output_model_id(update));
    Ok(Some(CollaborationInput {
        label: label("label", role)?,
        message: label("message", pick(&["Prompt", "prompt"]))?,
        model: label("model", model)?,
    }))
}

pub(super) fn child_key(id: &ExternalId, suffix: &str) -> Result<ExternalId, TranslationError> {
    let base = clip_utf8(id.as_str(), 512 - suffix.len() - 1);
    item_key(format!("{base}:{suffix}"))
}

pub(super) fn collaboration_event(
    id: &ExternalId,
    track: &CollaborationTrack,
) -> Result<AdapterEvent, TranslationError> {
    let agent_state = match track.state {
        _ if track.async_launched => "running",
        ToolState::Pending | ToolState::InProgress | ToolState::WaitingForApproval => "running",
        ToolState::Completed => "completed",
        ToolState::Failed => "errored",
        ToolState::Cancelled | ToolState::Declined => "interrupted",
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
