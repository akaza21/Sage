use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

use sage_acp_core::{MessageFields, ToolLookup, normalized_label_text};
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::decode::{
    always_allow_warning, category_label, object, offered_option_kinds, rpc_id, string,
    transition_tool,
};
use super::events::item_key;
use super::permission_text::{card_summary, permission_command};
use super::tool_classify::refine_permission_category;
use super::{AdapterEvent, Fields, StandardAcpTranslator, Translated, TranslationError};

const MAX_PERMISSION_REQUESTS: usize = 8;

impl StandardAcpTranslator {
    pub fn translate_permission_request_value(&mut self, frame: Value) -> Translated {
        self.translate_permission_request_value_with_roots(frame, &[])
    }

    pub fn translate_permission_request_value_with_roots(
        &mut self,
        frame: Value,
        workspace_roots: &[&Path],
    ) -> Translated {
        if self.terminal.is_some() {
            return Ok(vec![AdapterEvent::IgnoredLate]);
        }
        if frame.text("method") != Some("session/request_permission") {
            return Err(TranslationError::UnexpectedMethod);
        }
        let params = object(&frame, "params")?;
        self.validate_session(params.get("sessionId"))?;
        let request_id = rpc_id(frame.get("id"))?;
        let tool = object(&frame["params"], "toolCall")?;
        let tool_call_id: RequiredText<512> =
            RequiredText::new("toolCallId", string(tool, "toolCallId")?)?;
        let tool_id = tool_call_id.as_str();
        let repeated = |asked: &String| match asked == tool_id {
            true => Ok(vec![AdapterEvent::IgnoredDuplicate]),
            false => Err(TranslationError::ForeignId),
        };
        if let Some(asked) = self.resolved_permissions.get(request_id.as_str()) {
            return repeated(asked);
        }
        let collaboration = self.turn.collaborations.state(tool_id);
        let is_collab = collaboration.is_some();
        let current = match self.tools.lookup(tool_id) {
            ToolLookup::Present(state) => *state,
            ToolLookup::Tombstoned => return Ok(vec![AdapterEvent::IgnoredLate]),
            ToolLookup::Unknown => collaboration.ok_or(TranslationError::OrphanToolUpdate)?,
        };
        if current.is_terminal() {
            return Ok(vec![AdapterEvent::IgnoredLate]);
        }
        if let Some(asked) = self.turn.permissions.get(request_id.as_str()) {
            return repeated(asked);
        }
        let mut permissions = std::mem::take(&mut self.turn.permissions);
        permissions.retain(|_, asked| {
            self.permitted_state(asked)
                .is_some_and(|state| !state.is_terminal())
        });
        self.turn.permissions = permissions;
        if self.turn.permissions.len() >= MAX_PERMISSION_REQUESTS
            || self.turn.permissions.len() as u64 >= LIMITS.queues.server_requests_per_session
        {
            return Err(TranslationError::PermissionLimit);
        }
        if current != ToolState::WaitingForApproval {
            transition_tool(current, ToolState::WaitingForApproval)?;
        }
        let command = permission_command(tool, workspace_roots)?;
        let mut category = ToolCategory::Subagent;
        let mut relabel = None;
        let mut restated = false;
        if !is_collab {
            category = self.permission_category(tool_id, tool);
            relabel = self.adopt_permission_label(tool_id, tool);
            let record = self.record_mut(tool_id);
            restated = command.is_some() && record.input != command;
            if restated {
                record.input.clone_from(&command);
            }
        }
        let summary = match command {
            Some(command) => command,
            None => self.permission_summary(tool_id, category, tool, workspace_roots)?,
        };
        let offered_option_kinds = offered_option_kinds(params)?;
        match self.turn.collaborations.tracks.get_mut(tool_id) {
            Some(track) => track.state = ToolState::WaitingForApproval,
            None => self.update_tool_state(tool_id, ToolState::WaitingForApproval),
        }
        let asked = request_id.as_str().to_owned();
        self.turn.permissions.insert(asked, tool_id.to_owned());
        self.sync_tool_pin(tool_id);
        let mut events = Vec::with_capacity(2);
        if restated && relabel.is_none() {
            relabel = Some(self.stated_or_fallback_label(tool_id, category)?);
        }
        if let Some(label) = relabel {
            let snapshot = self.record(tool_id).map(|record| record.snapshot.clone());
            let snapshot = snapshot.unwrap_or_default();
            events.push(self.tool_card(
                tool_id,
                category,
                ToolState::WaitingForApproval,
                label,
                snapshot.output,
                snapshot.locations,
            )?);
        }
        let mut permission_key = format!("permission:{}", request_id.as_str());
        if permission_key.len() > 512 {
            let digest = Sha256::digest(request_id.as_str().as_bytes());
            permission_key = format!("permission:sha256:{digest:x}");
        }
        events.push(AdapterEvent::Item {
            external_key: item_key(permission_key)?,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: Some(ToolState::WaitingForApproval),
            payload: NormalizedPayload::PermissionRequest {
                user_input: None,
                category,
                summary,
                offered_option_kinds,
                always_allow_scopes: Default::default(),
                accepts_deny_reason: false,
                reason: always_allow_warning(self.profile, params),
                is_plan_approval: false,
            },
        });
        Ok(events)
    }

    fn permitted_state(&self, tool_id: &str) -> Option<ToolState> {
        let state = self.tools.get(tool_id).copied();
        state.or_else(|| self.turn.collaborations.state(tool_id))
    }

    fn adopt_permission_label(&mut self, tool_id: &str, tool: &Fields) -> Option<SafeText<512>> {
        let stated = self
            .record(tool_id)
            .and_then(|record| record.label.as_ref());
        if stated.is_some_and(|label| !self.generic_permission_label(label.as_str())) {
            return None;
        }
        let title = tool
            .text("title")
            .filter(|title| !title.trim().is_empty())?;
        let label: SafeText<512> = normalized_label_text("toolLabel", title).ok()?;
        self.record_mut(tool_id).label = Some(label.clone());
        Some(label)
    }

    fn permission_category(&mut self, tool_id: &str, tool: &Fields) -> ToolCategory {
        let requested = tool
            .text("kind")
            .map(ToolCategory::from_wire)
            .filter(|category| *category != ToolCategory::Other);
        let existing = self.record(tool_id).and_then(|record| record.category);
        let resolved = refine_permission_category(requested, existing, tool);
        if resolved != ToolCategory::Other {
            self.record_mut(tool_id).category = Some(resolved);
        }
        resolved
    }

    fn generic_permission_label(&self, label: &str) -> bool {
        [
            ToolCategory::Read,
            ToolCategory::Edit,
            ToolCategory::Create,
            ToolCategory::Delete,
            ToolCategory::Move,
            ToolCategory::List,
            ToolCategory::Search,
            ToolCategory::Execute,
            ToolCategory::Fetch,
            ToolCategory::WebSearch,
            ToolCategory::ImageView,
            ToolCategory::Think,
            ToolCategory::SwitchMode,
            ToolCategory::Mcp,
            ToolCategory::Subagent,
            ToolCategory::Other,
        ]
        .into_iter()
        .any(|category| label == category_label(self.profile, category))
    }

    pub(super) fn host_settled_tool(&self, tool_call_id: &str) -> bool {
        self.resolved_permissions
            .values()
            .any(|settled| settled == tool_call_id)
    }

    fn permission_summary(
        &self,
        tool_id: &str,
        category: ToolCategory,
        tool: &Fields,
        workspace_roots: &[&Path],
    ) -> Result<SafeText<65536>, TranslationError> {
        let stated = self
            .record(tool_id)
            .and_then(|record| record.label.as_ref());
        let named = stated.or_else(|| self.turn.collaborations.label(tool_id));
        if let Some(named) = named.filter(|label| !self.generic_permission_label(label.as_str())) {
            return card_summary(named.as_str(), category, tool, workspace_roots);
        }
        let tool = self.profile.other_tool_label;
        Ok(SafeText::new(
            "permissionSummary",
            format!("{tool} permission requested; awaiting your decision"),
        )?)
    }

    pub fn permission_decline_committed(
        &mut self,
        request_id: &str,
    ) -> Result<AdapterEvent, TranslationError> {
        let tool_id = self
            .turn
            .permissions
            .remove(request_id)
            .or_else(|| self.resolved_permissions.get(request_id).cloned())
            .ok_or(TranslationError::ForeignId)?;
        if self.resolved_permissions.contains_key(request_id) {
            return Ok(AdapterEvent::IgnoredDuplicate);
        }
        self.record_resolved_permission(request_id, &tool_id);
        self.move_permitted_tool(tool_id, ToolState::Declined, Some("Permission declined"))
    }

    pub(crate) fn permission_allow_settled(&mut self, request_id: &str) {
        if let Some(tool_id) = self.turn.permissions.remove(request_id) {
            self.record_resolved_permission(request_id, &tool_id);
            self.allowed_tools.push(tool_id);
        }
    }

    pub(crate) fn start_allowed_tools(&mut self) -> Translated {
        let mut allowed = std::mem::take(&mut self.allowed_tools);
        allowed.retain(|tool_id| {
            self.permitted_state(tool_id) == Some(ToolState::WaitingForApproval)
                && !self.turn.permissions.values().any(|asked| asked == tool_id)
        });
        allowed
            .into_iter()
            .map(|tool_id| self.move_permitted_tool(tool_id, ToolState::InProgress, None))
            .collect()
    }

    fn move_permitted_tool(
        &mut self,
        tool_id: String,
        target: ToolState,
        outcome: Option<&'static str>,
    ) -> Result<AdapterEvent, TranslationError> {
        let collaborations = &mut self.turn.collaborations;
        if let Some(event) = collaborations.settle_permission(&tool_id, target)? {
            return Ok(event);
        }
        let current = self
            .tools
            .get(&tool_id)
            .copied()
            .ok_or(TranslationError::OrphanToolUpdate)?;
        let settled = current.is_terminal();
        if !settled {
            transition_tool(current, target)?;
            self.update_tool_state(&tool_id, target);
        }
        let mut parked = Vec::new();
        self.settle_diffs(&tool_id, target, None, &mut parked)?;
        self.turn.carry.append(&mut parked);
        self.sync_tool_pin(&tool_id);
        if settled {
            return Ok(AdapterEvent::IgnoredDuplicate);
        }
        let record = self.record(&tool_id);
        let category = record.and_then(|record| record.category);
        let category = category.unwrap_or(ToolCategory::Other);
        let locations = record.map(|record| record.snapshot.locations.clone());
        let output = outcome
            .map(|outcome| SafeText::new("toolOutput", outcome))
            .transpose()?;
        let label = self.stated_or_fallback_label(&tool_id, category)?;
        let locations = locations.unwrap_or_default();
        self.tool_card(&tool_id, category, target, label, output, locations)
    }

    fn record_resolved_permission(&mut self, request_id: &str, tool_id: &str) {
        if self.resolved_permissions.len() >= MAX_PERMISSION_REQUESTS
            && let Some(oldest) = self.resolved_permissions.keys().next().cloned()
        {
            self.resolved_permissions.remove(&oldest);
        }
        self.resolved_permissions
            .insert(request_id.to_owned(), tool_id.to_owned());
    }
}
