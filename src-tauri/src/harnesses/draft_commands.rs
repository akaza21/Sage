use serde_json::{Value, json};

use super::HarnessCatalog;
use sage_acp_core::command_list::{
    AvailableCommand, CommandDispatch, placement::KnownCommandTable,
};
use sage_workbench_store::settings_store::SettingsStore;

const NO_PROJECT: &str = "";

impl HarnessCatalog {
    pub(crate) fn draft_commands(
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

    pub(crate) fn record_probed_commands(
        &self,
        settings: &SettingsStore,
        harness_id: &str,
    ) -> bool {
        self.registry
            .for_harness(harness_id)
            .and_then(|record| record.probed_commands())
            .is_some_and(|commands| record_draft_commands(settings, harness_id, None, &commands))
    }
}

pub(crate) fn record_draft_commands(
    settings: &SettingsStore,
    harness_id: &str,
    project_id: Option<&str>,
    commands: &[AvailableCommand],
) -> bool {
    let table = crate::harness_discovery::known_commands(harness_id).map(|table| table());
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

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_core::command_list::CommandSource;

    fn command(name: &str, source: CommandSource, dispatch: CommandDispatch) -> AvailableCommand {
        AvailableCommand::new(name, "Does a thing", None, source, dispatch).unwrap()
    }

    fn store() -> (std::path::PathBuf, SettingsStore) {
        let folder = std::env::temp_dir().join(format!("sage-drafts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let store = SettingsStore::open(&folder.join("settings.sqlite")).unwrap();
        (folder, store)
    }

    fn names(rows: &[Value]) -> Vec<&str> {
        rows.iter().filter_map(|row| row["name"].as_str()).collect()
    }

    #[test]
    fn a_draft_offers_the_last_reported_list_without_session_only_commands() {
        let (folder, settings) = store();
        let catalog = HarnessCatalog::default();
        assert_eq!(
            names(&catalog.draft_commands(&settings, "codex", Some("p1"))),
            ["skills"]
        );
        let reported = [
            command(
                "review-pr",
                CommandSource::Skill,
                CommandDispatch::Skill { path: "/s".into() },
            ),
            command(
                "deploy:ship",
                CommandSource::Plugin,
                CommandDispatch::Prompt,
            ),
            command("compact", CommandSource::Builtin, CommandDispatch::Action),
            command(
                "status",
                CommandSource::Builtin,
                CommandDispatch::Panel(sage_acp_core::command_list::CommandPanel::Status),
            ),
            command("review", CommandSource::Builtin, CommandDispatch::Prompt),
        ];
        assert!(record_draft_commands(
            &settings,
            "codex",
            Some("p1"),
            &reported
        ));
        assert!(!record_draft_commands(
            &settings,
            "codex",
            Some("p1"),
            &reported
        ));
        let rows = catalog.draft_commands(&settings, "codex", Some("p1"));
        assert_eq!(names(&rows), ["review-pr", "deploy:ship"]);
        assert_eq!(rows[1]["source"], "plugin");
        assert!(rows[0].get("sourceInfo").is_none());
        assert_eq!(
            names(&catalog.draft_commands(&settings, "codex", None)),
            names(&rows)
        );
        assert!(!record_draft_commands(&settings, "codex", Some("p1"), &[]));
        assert_eq!(
            names(&catalog.draft_commands(&settings, "codex", Some("p1"))).len(),
            2
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
