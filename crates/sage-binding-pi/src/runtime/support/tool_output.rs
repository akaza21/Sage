use sage_acp_core::{AdapterBatch, AdapterEvent, AdapterRuntimeError, ResourceMapper};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{SafeResourceLocation, ToolExecution, UnavailableResourceReason},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::super::PiRuntime;
use super::identity::external;
use crate::ToolOutcome;
use crate::bridge::files::Prepared;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory};

impl PiRuntime {
    /// Re-emits the gated tool's row as `WaitingForApproval` while Sage holds it for the
    /// user's decision, so the card never reads "Running" before anything runs (`L-S8`).
    pub(super) fn gated_tool_item(&mut self) -> Result<Option<AdapterEvent>, AdapterRuntimeError> {
        let Some(prepared) = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.pending.as_ref())
            .map(|pending| &pending.prepared)
        else {
            return Ok(None);
        };
        let tool_id = prepared.tool_id().to_owned();
        let extension_label = match prepared {
            Prepared::Extension(extension) => Some(extension.label.clone()),
            Prepared::Edit(_) | Prepared::Shell(_) => None,
        };
        let mut payload = self
            .active_turn
            .as_ref()
            .and_then(|turn| turn.tools.get(&tool_id))
            .cloned()
            .ok_or(AdapterRuntimeError::Operation)?;
        if let (
            Some(label),
            NormalizedPayload::ToolCall {
                category,
                label: shown,
                locations,
                ..
            },
        ) = (extension_label, &mut payload)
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
            Some(ToolState::WaitingForApproval),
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
        detail: Option<String>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piItemId", external_id.clone())?;

        let root = self.bridge.as_ref().map(|bridge| bridge.workspace.root());
        let path = path.map(|path| match root {
            Some(root) if std::path::Path::new(&path).is_relative() => {
                root.join(&path).to_string_lossy().into_owned()
            }
            _ => path,
        });
        let payload = tool_start_payload(
            name,
            path.as_deref(),
            command.as_deref(),
            detail.as_deref(),
            resources,
        )?;
        self.cache_tool(external_id, payload.clone(), false)?;
        self.item(
            id,
            ItemLifecycle::Started,
            Some(ToolState::InProgress),
            payload,
        )
    }

    pub(in crate::runtime) fn follow_delivered_answers(
        &mut self,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let next = self.advance_questions()?;
        let Some(tool) = self.bridge.as_mut().and_then(|b| b.started_tool.take()) else {
            return Ok(next);
        };
        let (mut events, egress) = next.map(AdapterBatch::into_parts).unwrap_or_default();
        events.insert(0, self.tool_updated(tool, None)?);
        AdapterBatch::new(events, egress).map(Some)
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

        let outcome = match self.bridge.as_ref() {
            Some(bridge)
                if outcome == ToolOutcome::Failed && bridge.declined.contains(&external_id) =>
            {
                ToolOutcome::Declined
            }
            _ => outcome,
        };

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
    detail: Option<&str>,
    resources: &dyn ResourceMapper,
) -> Result<NormalizedPayload, AdapterRuntimeError> {
    let mut execution = ToolExecution::default();
    let roots = resources.lexical_roots();
    let sanitize_input = |raw: &str| {
        sage_acp_core::sanitize_command_summary_with_roots(raw, &roots)
            .ok()
            .filter(|s| !s.as_str().trim().is_empty())
    };
    let (category, label, locations, input_summary) = if let Some((server, tool)) =
        super::identity::parse_mcp_tool(&name)
        && let Ok(server_text) = SafeText::new("mcpServer", server)
    {
        execution.mcp_server = Some(Box::new(server_text));
        let input_summary = detail.and_then(sanitize_input);
        (
            ToolCategory::Mcp,
            tool.to_owned(),
            Default::default(),
            input_summary,
        )
    } else {
        let category = match name.as_str() {
            "read" => ToolCategory::Read,
            "edit" | "write" => ToolCategory::Edit,
            "bash" | "powershell" | "codemode" => ToolCategory::Execute,
            "grep" | "find" | "ls" | "tool_search" => ToolCategory::Search,
            "ask_question" => ToolCategory::Think,
            _ => ToolCategory::Other,
        };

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
        let input_summary = match category {
            ToolCategory::Execute => command.or(detail).and_then(sanitize_input),
            ToolCategory::Search | ToolCategory::Think => detail.and_then(sanitize_input),
            _ => None,
        };
        let label = tool_label(&name, shown, input_summary.as_ref().map(SafeText::as_str));
        let locations = match location {
            Some(location) => BoundedVec::<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>::new(
                "locations",
                vec![location],
            )
            .map_err(|_| AdapterRuntimeError::Frame)?,
            None => Default::default(),
        };
        (category, label, locations, input_summary)
    };
    Ok(NormalizedPayload::ToolCall {
        execution,
        category,
        label: sage_acp_core::normalized_label_text::<512>("toolLabel", &label)
            .map_err(|_| AdapterRuntimeError::Frame)?,
        input_summary,
        output_summary: None,
        locations,
        command_activity: Default::default(),
    })
}

fn first_non_empty_line(s: &str) -> &str {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

fn tool_label(name: &str, path: Option<&str>, input: Option<&str>) -> String {
    let input_line = input.map(first_non_empty_line).filter(|s| !s.is_empty());
    match name {
        "read" => format!("Read {}", path.unwrap_or("a file")),
        "edit" => format!("Edited {}", path.unwrap_or("a file")),
        "write" => format!("Wrote {}", path.unwrap_or("a file")),
        "grep" => match (input_line, path) {
            (Some(pat), Some(p)) => format!("Search {pat} in {p}"),
            (Some(pat), None) => format!("Search {pat}"),
            (None, Some(p)) => format!("Searched {p}"),
            (None, None) => "Searched files".into(),
        },
        "find" => match (input_line, path) {
            (Some(pat), Some(p)) => format!("Find {pat} in {p}"),
            (Some(pat), None) => format!("Find {pat}"),
            (None, Some(p)) => format!("Searched {p}"),
            (None, None) => "Searched files".into(),
        },
        "ls" => format!("Listed {}", path.unwrap_or("a folder")),
        "tool_search" => match input_line {
            Some(q) => format!("Search tools: {q}"),
            None => "Search tools".into(),
        },
        "codemode" => match input_line {
            Some(line) => format!("codemode: {line}"),
            None => "Run codemode".into(),
        },
        "ask_question" => "Ask user".into(),
        "bash" | "powershell" => match input_line {
            Some(cmd) => cmd.to_owned(),
            None => "Shell command".into(),
        },
        _ => name.into(),
    }
}
