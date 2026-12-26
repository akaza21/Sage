use sage_acp_core::{
    AdapterEvent, AdapterIdentity, AdapterModel, AdapterRuntimeError, OrAdapterError,
};
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload, ToolCategory, session_event::SessionScopedEvent},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::LIMITS;

use super::super::PiRuntime;
use crate::ModelSummary;

impl PiRuntime {
    pub(super) fn identity(
        &self,
        external_id: ExternalId,
        turn_id: Option<ExternalId>,
        client: Option<RequiredText<512>>,
    ) -> AdapterIdentity {
        AdapterIdentity {
            binding_digest: self.binding_digest,
            runtime_epoch: self.runtime_epoch,
            session_id: self.session_id.clone(),
            external_id,
            turn_id,
            turn_client_message_id: client,
        }
    }

    pub(super) fn session_event(&self, event: SessionScopedEvent) -> AdapterEvent {
        match self.external_session.clone() {
            Some(session) => AdapterEvent::Session {
                id: self.identity(session, None, None),
                event,
            },
            None => AdapterEvent::IgnoredLate,
        }
    }

    pub(super) fn listed_model(&self, key: &str) -> Option<&ModelSummary> {
        self.available_models.iter().find(|model| model.is(key))
    }

    pub(super) fn current_model(&self) -> Option<&ModelSummary> {
        self.listed_model(self.current_model.as_deref()?)
    }

    pub(super) fn turn_identity(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let turn = self.active_turn.as_ref().or_operation()?;
        self.item_identity(turn.external_id.clone())
    }

    pub(super) fn item_identity(
        &self,
        id: ExternalId,
    ) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let turn = self.active_turn.as_ref().or_operation()?;
        Ok(self.identity(
            id,
            Some(turn.external_id.clone()),
            Some(turn.client_message_id.clone()),
        ))
    }

    pub(super) fn item(
        &self,
        id: ExternalId,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        Ok(AdapterEvent::Item {
            id: self.item_identity(id)?,
            lifecycle,
            tool_state,
            payload,
        })
    }

    pub(super) fn plan_item(
        &self,
        entries: Vec<sage_acp_protocol::intent::NormalizedPlanEntry>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id =
            ExternalId::new("planItemId", crate::translator::plan::PI_PLAN_ITEM_ID).or_frame()?;
        let entries =
            sage_acp_protocol::contract::BoundedVec::new("planEntries", entries).or_frame()?;
        self.item(
            id,
            ItemLifecycle::Completed,
            None,
            NormalizedPayload::PlanEntries { entries },
        )
    }

    pub(super) fn turn_event(
        &self,
        turn_key: &str,
        state: TurnState,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let turn = self.active_turn.as_ref();
        turn.filter(|turn| turn.external_id.as_str() == turn_key)
            .or_operation()?;
        Ok(AdapterEvent::Turn {
            id: self.turn_identity()?,
            state,
        })
    }

    pub(super) fn next_local_item(
        &mut self,
        kind: &str,
    ) -> Result<ExternalId, AdapterRuntimeError> {
        self.active_turn.as_ref().or_operation()?;
        self.next_item = self
            .next_item
            .checked_add(1)
            .filter(|value| *value <= i64::MAX as u64)
            .or_operation()?;
        external(
            "piItemId",
            format!("pi-{kind}-{}-{}", self.runtime_epoch.get(), self.next_item),
        )
    }

    pub(super) fn is_edit_tool(&self, external_id: &str) -> bool {
        let turn = self.active_turn.as_ref();
        matches!(
            turn.and_then(|turn| turn.tools.get(external_id)),
            Some(NormalizedPayload::ToolCall {
                category: ToolCategory::Edit,
                ..
            })
        )
    }

    pub(super) fn update_tool(
        &mut self,
        external_id: &str,
        output: Option<String>,
        terminal: bool,
    ) -> Result<NormalizedPayload, AdapterRuntimeError> {
        let turn = self.active_turn.as_ref().or_operation()?;
        let mut payload = turn.tools.get(external_id).cloned().or_operation()?;
        if let NormalizedPayload::ToolCall { output_summary, .. } = &mut payload {
            *output_summary = output
                .map(|output| {
                    sage_acp_core::bounded_redacted_safe_text::<65_536>("toolOutput", &output)
                })
                .transpose()
                .or_frame()?;
        }
        self.cache_tool(external_id.to_owned(), payload.clone(), terminal)?;
        Ok(payload)
    }
}

pub(super) fn model_event(
    models: &[ModelSummary],
    current: Option<&str>,
) -> Result<AdapterEvent, AdapterRuntimeError> {
    if models.len() > LIMITS.wire.models_or_config_entries as usize {
        return Err(AdapterRuntimeError::BatchCount);
    }
    let mut bytes = 0;
    let mut output: Vec<AdapterModel> = Vec::with_capacity(models.len());
    for model in models {
        let id = model.key().or_frame()?;
        let name = model.label(512);
        bytes += id.len() + name.len();
        if bytes > LIMITS.wire.models_or_config_bytes as usize
            || output.iter().any(|other| other.id.as_str() == id)
        {
            return Err(AdapterRuntimeError::BatchBytes);
        }
        output.push(AdapterModel {
            is_default: current == Some(id.as_str()),
            id: RequiredText::new("modelId", id).or_frame()?,
            name: RequiredText::new("modelName", name).or_frame()?,
        });
    }
    Ok(AdapterEvent::Models {
        models: output,
        next_cursor: None,
    })
}

pub(super) fn external(
    field: &'static str,
    value: String,
) -> Result<ExternalId, AdapterRuntimeError> {
    ExternalId::new(field, value).or_frame()
}

pub(in crate::runtime) fn unsupported(
    kind: impl Into<String>,
    summary: impl Into<String>,
) -> AdapterEvent {
    AdapterEvent::Unsupported(unsupported_payload(kind, summary))
}

pub(super) fn unsupported_payload(
    kind: impl Into<String>,
    summary: impl Into<String>,
) -> NormalizedPayload {
    NormalizedPayload::Unsupported {
        external_kind: SafeText::new("externalKind", kind).expect("Pi kind is bounded"),
        summary: SafeText::new("unsupportedSummary", summary).expect("fixed bounded summary"),
    }
}

pub(super) fn parse_mcp_tool(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    (!server.is_empty() && !tool.is_empty()).then_some((server, tool))
}
