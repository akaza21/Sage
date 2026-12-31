use serde_json::{Value, json};

use crate::HarnessCatalog;
use sage_acp_core::{AvailableCommand, CommandDispatch, KnownCommandTable};
use sage_workbench_store::SettingsStore;

const NO_PROJECT: &str = "";

impl HarnessCatalog {
    pub fn draft_commands(
        &self,
        settings: &SettingsStore,
        harness_id: &str,
        project_id: Option<&str>,
    ) -> Vec<Value> {
        let stored = settings
            .draft_commands(harness_id, project_id.unwrap_or(NO_PROJECT))
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<Vec<Value>>(&json).ok());
        stored.unwrap_or_else(|| {
            self.draft_builtin_commands(harness_id)
                .into_iter()
                .map(|name| {
                    json!({"name": name, "description": "Built-in", "inputHint": null,
                        "source": "builtin", "placement": {"section": "skillsAndCommands"}})
                })
                .collect()
        })
    }

    pub fn record_probed_commands(&self, settings: &SettingsStore, harness_id: &str) -> bool {
        self.registry
            .probe_commands(
                harness_id,
                sage_acp_service::ProbePriority::Speculative,
                false,
            )
            .is_some_and(|commands| record_draft_commands(settings, harness_id, None, &commands))
    }
}

pub fn record_draft_commands(
    settings: &SettingsStore,
    harness_id: &str,
    project_id: Option<&str>,
    commands: &[AvailableCommand],
) -> bool {
    let table = sage_acp_service::known_commands(harness_id).map(|table| table());
    let rows: Vec<Value> = commands
        .iter()
        .filter(|command| runs_from_draft(command, table))
        .filter_map(row)
        .collect();
    if rows.is_empty() {
        return false;
    }
    serde_json::to_string(&rows).is_ok_and(|json| {
        settings
            .record_draft_commands(harness_id, project_id.unwrap_or(NO_PROJECT), &json)
            .unwrap_or(false)
    })
}

fn runs_from_draft(command: &AvailableCommand, table: Option<&KnownCommandTable>) -> bool {
    matches!(
        command.dispatch,
        CommandDispatch::Prompt | CommandDispatch::CommandTurn | CommandDispatch::Skill { .. }
    ) && command.placement.control.is_none()
        && !table.is_some_and(|table| table.needs_session(&command.name))
}

fn row(command: &AvailableCommand) -> Option<Value> {
    let mut value = serde_json::to_value(command).ok()?;
    value.as_object_mut()?.remove("sourceInfo");
    Some(value)
}
