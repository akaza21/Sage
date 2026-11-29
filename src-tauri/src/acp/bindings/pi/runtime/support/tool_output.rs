use crate::acp::bindings::adapter::{AdapterEvent, AdapterRuntimeError, ResourceMapper};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{SafeResourceLocation, ToolExecution, UnavailableResourceReason},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::super::PiRuntime;
use super::identity::external;
use crate::acp::bindings::pi::ToolOutcome;
use crate::acp::bindings::pi::bridge::files::Prepared;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory};

impl PiRuntime {
    /// The bridge's source metadata supersedes name-based presentation hints.
    pub(super) fn extension_tool_started(
        &mut self,
    ) -> Result<Option<AdapterEvent>, AdapterRuntimeError> {
        let Some(Prepared::Extension(extension)) = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.pending.as_ref())
            .map(|pending| &pending.prepared)
        else {
            return Ok(None);
        };
        let tool_id = extension.tool_id.clone();
        let label = extension.label.clone();
        let mut payload = self
            .active_turn
            .as_ref()
            .and_then(|turn| turn.tools.get(&tool_id))
            .cloned()
            .ok_or(AdapterRuntimeError::Operation)?;
        if let NormalizedPayload::ToolCall {
            category,
            label: shown,
            locations,
            ..
        } = &mut payload
        {
            if *category != ToolCategory::Mcp {
                *category = ToolCategory::Extension;
                *shown = label;
            }
            *locations = Default::default();
        }
        self.cache_tool(tool_id.clone(), payload.clone(), false)?;
        self.item(
            external("piItemId", tool_id)?,
            ItemLifecycle::Streaming,
            Some(ToolState::InProgress),
            payload,
        )
        .map(Some)
    }

    pub(super) fn tool_started(
        &mut self,
        external_id: String,
        name: String,
        path: Option<String>,
        command: Option<String>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piItemId", external_id.clone())?;
        // Pi resolves a relative path against its working folder, the project root.
        let root = self.bridge.as_ref().map(|bridge| bridge.workspace.root());
        let path = path.map(|path| match root {
            Some(root) if std::path::Path::new(&path).is_relative() => {
                root.join(&path).to_string_lossy().into_owned()
            }
            _ => path,
        });
        let payload = tool_start_payload(name, path.as_deref(), command.as_deref(), resources)?;
        self.cache_tool(external_id, payload.clone(), false)?;
        self.item(
            id,
            ItemLifecycle::Started,
            Some(ToolState::InProgress),
            payload,
        )
    }

    pub(super) fn tool_updated(
        &mut self,
        external_id: String,
        output: Option<String>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piItemId", external_id.clone())?;
        let payload = self.update_tool(&external_id, output, false)?;
        self.item(
            id,
            ItemLifecycle::Streaming,
            Some(ToolState::InProgress),
            payload,
        )
    }

    pub(super) fn tool_terminal(
        &mut self,
        external_id: String,
        outcome: ToolOutcome,
        output: Option<String>,
        exit_code: Option<i32>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piItemId", external_id.clone())?;
        // The user declined its approval; Pi reports that as an error.
        let outcome = match self.bridge.as_ref() {
            Some(bridge)
                if outcome == ToolOutcome::Failed && bridge.declined.contains(&external_id) =>
            {
                ToolOutcome::Declined
            }
            _ => outcome,
        };
        // A finished edit shows its diff; Pi's own success line adds nothing.
        let output = output
            .filter(|_| outcome != ToolOutcome::Completed || !self.is_edit_tool(&external_id));
        let mut payload = self.update_tool(&external_id, output, true)?;
        if let (Some(code), NormalizedPayload::ToolCall { execution, .. }) =
            (exit_code, &mut payload)
        {
            execution.exit_code = Some(code);
        }
        let (lifecycle, state) = match outcome {
            ToolOutcome::Completed => (ItemLifecycle::Completed, ToolState::Completed),
            ToolOutcome::Failed => (ItemLifecycle::Failed, ToolState::Failed),
            ToolOutcome::Declined => (ItemLifecycle::Cancelled, ToolState::Declined),
            ToolOutcome::Cancelled => (ItemLifecycle::Cancelled, ToolState::Cancelled),
        };
        self.item(id, lifecycle, Some(state), payload)
    }
}

pub(super) fn tool_start_payload(
    name: String,
    path: Option<&str>,
    command: Option<&str>,
    resources: &dyn ResourceMapper,
) -> Result<NormalizedPayload, AdapterRuntimeError> {
    let mut execution = ToolExecution::default();
    let (category, label, locations, input_summary) = if let Some((server, tool)) =
        super::identity::parse_mcp_tool(&name)
        && let Ok(server_text) = SafeText::new("mcpServer", server)
    {
        execution.mcp_server = Some(Box::new(server_text));
        (ToolCategory::Mcp, tool.to_owned(), Default::default(), None)
    } else {
        let category = match name.as_str() {
            "read" => ToolCategory::Read,
            "edit" | "write" => ToolCategory::Edit,
            "bash" | "powershell" => ToolCategory::Execute,
            "grep" | "find" | "ls" => ToolCategory::Search,
            _ => ToolCategory::Other,
        };
        // A path that does not exist yet, such as a failed read, keeps its name.
        let location = path.map(|path| match resources.map_existing(path) {
            Ok(resource) => SafeResourceLocation::Resource { resource },
            Err(reason @ UnavailableResourceReason::Missing) => {
                resources.map_missing_display(path).map_or_else(
                    || SafeResourceLocation::unavailable(reason),
                    |shown| SafeResourceLocation::unavailable_with_display(reason, shown),
                )
            }
            Err(reason) => SafeResourceLocation::unavailable(reason),
        });
        let shown = match &location {
            Some(SafeResourceLocation::Resource { resource }) => {
                Some(resource.relative_path.as_str())
            }
            Some(SafeResourceLocation::Unavailable {
                display_resource: Some(resource),
                ..
            }) => Some(resource.relative_path.as_str()),
            _ => None,
        };
        let label = tool_label(&name, shown);
        let locations = match location {
            Some(location) => BoundedVec::<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>::new(
                "locations",
                vec![location],
            )
            .map_err(|_| AdapterRuntimeError::Frame)?,
            None => Default::default(),
        };
        // The same one-line, redacted command the approval card shows.
        let input_summary = command
            .filter(|_| category == ToolCategory::Execute)
            .and_then(|command| {
                crate::acp::bindings::command_summary::sanitize_command_summary(command).ok()
            });
        (category, label, locations, input_summary)
    };
    Ok(NormalizedPayload::ToolCall {
        execution,
        category,
        label: SafeText::new("toolLabel", label).map_err(|_| AdapterRuntimeError::Frame)?,
        input_summary,
        output_summary: None,
        locations,
        command_activity: Default::default(),
    })
}

fn tool_label(name: &str, path: Option<&str>) -> String {
    let (verb, target) = match name {
        "read" => ("Read", "a file"),
        "edit" => ("Edited", "a file"),
        "write" => ("Wrote", "a file"),
        "grep" | "find" => ("Searched", "files"),
        "ls" => ("Listed", "a folder"),
        "bash" | "powershell" => return "Shell command".into(),
        _ => return name.into(),
    };
    format!("{verb} {}", path.unwrap_or(target))
}
