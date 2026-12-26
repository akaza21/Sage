use sage_acp_core::{MessageFields, ToolLookup, browse_tool_summary};
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{ExternalId, ToolCategory},
    lifecycle::ToolState,
};

use super::decode::{Locations, parse_tool_state, string, transition_tool};
use super::diff_content::ToolFrame;
use super::structural_tools::file_action_label;
use super::tool_classify::{refine_category, structured_input_summary};
use super::tool_input::command_input_patch;
use super::tool_mcp::mcp_tool_info;
use super::tool_snapshots::{CommandSnapshot, path_locations, stated_output};
use super::{
    AdapterEvent, Fields, ResourceMapper, StandardAcpTranslator, Translated, TranslationError,
};

pub(super) const POST_TERMINAL_TOOL_MUTATION: &str =
    "ACP harness mutated a settled tool call after it reached a terminal state";

impl StandardAcpTranslator {
    pub(super) fn tool_call(
        &mut self,
        update: &Fields,
        resources: &impl ResourceMapper,
    ) -> Translated {
        let id: ExternalId = RequiredText::new("toolCallId", string(update, "toolCallId")?)?;
        if let Some(events) = self.try_focus_call(&id, update)? {
            return Ok(events);
        }
        if let Some(events) = self.try_step_plan(&id, update, true)? {
            return Ok(events);
        }
        if let Some(events) = self.try_collaboration_call(&id, update)? {
            return Ok(events);
        }
        let base = update
            .text("kind")
            .map_or(ToolCategory::Other, ToolCategory::from_wire);
        let mcp = mcp_tool_info(update, base == ToolCategory::Mcp);
        let category = refine_category(base, update, mcp.as_ref(), resources);
        let state = parse_tool_state(update.get("status"), ToolState::Pending)?;
        match self.tools.lookup(id.as_str()) {
            ToolLookup::Present(current) if *current == state => {
                return Ok(vec![AdapterEvent::IgnoredDuplicate]);
            }
            ToolLookup::Present(_) => return Err(TranslationError::DuplicateTool),
            ToolLookup::Tombstoned => return Ok(vec![AdapterEvent::IgnoredLate]),
            ToolLookup::Unknown => {}
        }
        let locations = path_locations(category, update, resources)?.unwrap_or_default();
        let snapshot = CommandSnapshot {
            output: stated_output(category, update)?.flatten(),
            locations: locations.clone(),
        };
        let snapshot = self.admit_snapshot(id.as_str(), snapshot);
        if !self.admit_tool_state(id.as_str(), state) {
            return Ok(vec![AdapterEvent::IgnoredLate]);
        }
        let output = snapshot.output.clone();
        let input = command_input_patch(category, update, false, resources)
            .flatten()
            .or_else(|| browse_tool_summary("toolInput", update))
            .or_else(|| structured_input_summary(category, update, resources));
        let record = self.record_mut(id.as_str());
        record.category = Some(category);
        record.snapshot = snapshot;
        record.input = input;
        let label = self.resolve_tool_label(id.as_str(), update, category, mcp.as_ref())?;
        let frame = ToolFrame {
            id: &id,
            update,
            resources,
            state,
            late: false,
        };
        let mut outcome = self.content_events(&frame)?;
        let category = self.finalize_write_create(&frame, category, &mut outcome)?;
        self.record_mut(id.as_str()).category = Some(category);
        let label = match file_action_label(&frame, category, &locations, &outcome.observed)? {
            Some(file) => {
                self.record_mut(id.as_str()).label = Some(file.clone());
                file
            }
            None => label,
        };
        let terminal_output = outcome.terminal_output.as_deref();
        self.record_command_outcome(
            id.as_str(),
            category,
            update,
            terminal_output,
            resources,
            mcp.as_ref(),
        )?;
        let operation = outcome.first_operation();
        self.update_tool_detail(&frame, category, mcp.as_ref(), operation);
        self.record_diffs(id.as_str(), outcome.observed);
        self.show_tool(&frame, category, label, output, locations, outcome.events)
    }

    pub(super) fn tool_update(
        &mut self,
        update: &Fields,
        resources: &impl ResourceMapper,
    ) -> Translated {
        let id: ExternalId = RequiredText::new("toolCallId", string(update, "toolCallId")?)?;
        if let Some(events) = self.try_focus_update(&id, update)? {
            return Ok(events);
        }
        if let Some(events) = self.try_step_plan(&id, update, false)? {
            return Ok(events);
        }
        if let Some(events) = self.try_collaboration_update(&id, update)? {
            return Ok(events);
        }
        let current = match self.tools.lookup(id.as_str()) {
            ToolLookup::Present(current) => *current,
            ToolLookup::Tombstoned => return Ok(vec![AdapterEvent::IgnoredLate]),
            ToolLookup::Unknown => return Err(TranslationError::OrphanToolUpdate),
        };
        let reported = parse_tool_state(update.get("status"), current)?;
        let next = self.reported_state(id.as_str(), current, reported);
        let record = self
            .record(id.as_str())
            .ok_or(TranslationError::OrphanToolUpdate)?;
        let base = record.category.ok_or(TranslationError::OrphanToolUpdate)?;
        let mcp = mcp_tool_info(update, base == ToolCategory::Mcp);
        let category = refine_category(base, update, mcp.as_ref(), resources);
        let stated_locations = path_locations(category, update, resources)?;
        let stated = stated_output(category, update)?;
        let input = command_input_patch(category, update, record.input.is_some(), resources)
            .or_else(|| match record.input {
                Some(_) => None,
                None => structured_input_summary(category, update, resources).map(Some),
            });
        let changed = input.as_ref().is_some_and(|input| record.input != *input)
            || stated
                .as_ref()
                .is_some_and(|output| record.snapshot.output != *output)
            || self.reports_new_exit_code(id.as_str(), category, update)
            || stated_locations.is_some()
            || update.contains_key("title");
        let output = stated.unwrap_or_else(|| record.snapshot.output.clone());
        let locations = stated_locations.unwrap_or_else(|| record.snapshot.locations.clone());
        let frame = ToolFrame {
            id: &id,
            update,
            resources,
            state: next,
            late: current.is_terminal(),
        };
        let mut outcome = self.content_events(&frame)?;
        let changed = changed || outcome.terminal_output.is_some();
        let category = self.finalize_write_create(&frame, category, &mut outcome)?;
        let file_label = file_action_label(&frame, category, &locations, &outcome.observed)?;
        let operation = outcome.first_operation();
        let refreshed = self.record_diffs(id.as_str(), outcome.observed);
        if current.is_terminal() {
            return self.late_update(&frame, current, changed, refreshed, outcome.events);
        }
        if next == current && !changed && !refreshed && outcome.events.is_empty() {
            return Ok(vec![AdapterEvent::IgnoredDuplicate]);
        }
        if next != current {
            transition_tool(current, next)?;
        }
        let snapshot = CommandSnapshot {
            output,
            locations: locations.clone(),
        };
        let snapshot = self.admit_snapshot(id.as_str(), snapshot);
        if let Some(input) = input {
            self.record_mut(id.as_str()).input = input;
        }
        let terminal_output = outcome.terminal_output.as_deref();
        self.record_command_outcome(
            id.as_str(),
            category,
            update,
            terminal_output,
            resources,
            mcp.as_ref(),
        )?;
        self.update_tool_detail(&frame, category, mcp.as_ref(), operation);
        let label = match file_label {
            Some(label) => {
                self.record_mut(id.as_str()).label = Some(label.clone());
                label
            }
            None => self.resolve_tool_label(id.as_str(), update, category, mcp.as_ref())?,
        };
        let output = snapshot.output.clone().or_else(|| {
            let browsed = category != ToolCategory::Execute;
            browsed.then(|| browse_tool_summary("toolOutput", update))?
        });
        let record = self.record_mut(id.as_str());
        record.category = Some(category);
        record.snapshot = snapshot;
        if next != current {
            self.update_tool_state(id.as_str(), next);
        }
        self.show_tool(&frame, category, label, output, locations, outcome.events)
    }

    fn late_update(
        &mut self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
        current: ToolState,
        changed: bool,
        refreshed: bool,
        mut events: Vec<AdapterEvent>,
    ) -> Translated {
        let id = frame.id.as_str();
        let restated = frame.state != current;
        if restated {
            if !self.host_settled_tool(id) {
                return Err(TranslationError::TerminalConflict);
            }
            if frame.state.is_terminal() {
                let first = self
                    .record_mut(id)
                    .settled_report
                    .get_or_insert(frame.state);
                if *first != frame.state {
                    return Err(TranslationError::TerminalConflict);
                }
            }
        }
        if changed {
            tracing::warn!(tool_state = ?current, "{POST_TERMINAL_TOOL_MUTATION}");
        }
        self.settle_diffs(id, current, Some(frame.resources), &mut events)?;
        if events.is_empty() {
            events.push(if changed || refreshed || restated {
                AdapterEvent::IgnoredLate
            } else {
                AdapterEvent::IgnoredDuplicate
            });
        }
        Ok(events)
    }

    fn show_tool(
        &mut self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
        category: ToolCategory,
        label: SafeText<512>,
        output: Option<SafeText<65536>>,
        locations: Locations,
        changes: Vec<AdapterEvent>,
    ) -> Translated {
        let id = frame.id.as_str();
        let mut events =
            vec![self.tool_card(id, category, frame.state, label, output, locations)?];
        events.extend(changes);
        self.settle_diffs(id, frame.state, Some(frame.resources), &mut events)?;
        self.sync_tool_pin(id);
        Ok(events)
    }
}
