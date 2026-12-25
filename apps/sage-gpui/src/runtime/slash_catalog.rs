//! Read-only composer slash-command catalog (live warm session commands, probed/persisted
//! draft commands, universal native controls `/goal`, `/model`, `/effort`, `/access`, and
//! Sage workbench commands) plus async live-command persistence.

use std::collections::HashSet;

use sage_acp_core::{AvailableCommand, CommandDispatch, CommandList, CommandSource, NativeControl};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::AppResult;
use serde_json::Value;

use super::{BackendRuntime, RuntimeInner};

/// Unified slash command entry displayed in the GPUI `/` popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandEntry {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    pub source_label: Option<String>,
    pub is_sage_builtin: bool,
    pub is_action: bool,
    /// When set, the command maps to a native Sage UI control (e.g. `ModelPicker`, `GoalEditor`).
    pub native_control: Option<NativeControl>,
}

impl BackendRuntime {
    /// Returns the live slash-command catalog revision for cache invalidation.
    pub fn live_commands_revision(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
    ) -> u64 {
        self.live_commands(project_id, chat_id, session_id, runtime_epoch)
            .map_or(0, |commands| commands.revision)
    }

    /// Pure read-only slash command catalog for the active chat/harness: live session commands
    /// when warm (filtering unsupported panel-only entries), falling back to persisted/probed
    /// draft commands + curated built-ins when cold, plus universal controls and Sage built-ins.
    pub fn slash_commands_for_composer(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
        harness_id: &str,
    ) -> Vec<SlashCommandEntry> {
        let mut out: Vec<SlashCommandEntry> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        let live = self.live_commands(project_id, chat_id, session_id, runtime_epoch);
        for cmd in live.iter().flat_map(|live| &live.commands) {
            let opens_panel = matches!(cmd.dispatch, CommandDispatch::Panel(_))
                || cmd.placement.control == Some(NativeControl::McpPanel);
            if !opens_panel && seen.insert(cmd.name.to_ascii_lowercase()) {
                out.push(from_available_command(cmd));
            }
        }

        if out.is_empty() && !harness_id.is_empty() {
            for value in
                self.inner
                    .harnesses
                    .draft_commands(&self.inner.settings, harness_id, project_id)
            {
                let text = |keys: &[&str]| {
                    let found = keys.iter().find_map(|key| value.get(key));
                    found.and_then(Value::as_str).map(str::to_owned)
                };
                let Some(name) = text(&["name"]) else {
                    continue;
                };
                let native_control = value
                    .pointer("/placement/control")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<NativeControl>(v).ok());
                if draft_dispatch_is_panel(&value)
                    || native_control == Some(NativeControl::McpPanel)
                    || !seen.insert(name.to_ascii_lowercase())
                {
                    continue;
                }
                out.push(SlashCommandEntry {
                    name,
                    description: text(&["description"])
                        .unwrap_or_else(|| "Harness command".to_owned()),
                    hint: text(&["inputHint", "argumentHint"]),
                    source_label: text(&["sourceLabel", "source"]),
                    is_sage_builtin: false,
                    is_action: draft_dispatch_kind(&value) == Some("action"),
                    native_control,
                });
            }
            if let Some(table_fn) = sage_acp_service::known_commands(harness_id) {
                for (name, control) in table_fn().native_controls() {
                    push_control(&mut out, &mut seen, name, control);
                }
            }
        }

        for (name, control) in [
            ("goal", NativeControl::GoalEditor),
            ("model", NativeControl::ModelPicker),
            ("effort", NativeControl::EffortPicker),
            ("access", NativeControl::AccessMenu),
        ] {
            push_control(&mut out, &mut seen, name, control);
        }

        for (name, desc) in [
            ("new", "Start a new projectless chat"),
            ("plan", "Toggle plan mode"),
            ("changes", "Open workspace Changes diff lens"),
            ("overview", "Show Overview under the chats in the sidebar"),
            ("files", "Quick-open a workspace file"),
            ("usage", "Refresh provider usage and quota"),
            ("editor", "Switch to Editor mode"),
            ("settings", "Open Settings"),
            ("clear-draft", "Clear draft attachments and context chips"),
        ] {
            if seen.insert(name.to_owned()) {
                out.push(SlashCommandEntry {
                    name: name.to_owned(),
                    description: desc.to_owned(),
                    hint: None,
                    source_label: Some("Sage".to_owned()),
                    is_sage_builtin: true,
                    is_action: false,
                    native_control: None,
                });
            }
        }
        out
    }

    fn live_commands(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
    ) -> Option<CommandList> {
        let owner = RuntimeOwner {
            project_id: SageProjectId::parse(project_id?).ok()?,
            chat_id: SageChatId::parse(chat_id?).ok()?,
            session_id: SageAgentSessionId::parse(session_id?).ok()?,
            runtime_epoch: runtime_epoch?,
        };
        let state = self.inner.acp.available_commands(&owner)?;
        Some(state.snapshot())
    }

    fn harness_id_of(&self, binding_id: &str) -> Option<String> {
        self.harness_definitions()
            .into_iter()
            .find(|h| h.binding_id.as_deref() == Some(binding_id) || h.id == binding_id)
            .map(|h| h.id)
    }

    /// Persists live slash commands advertised by an activated session into `draft_commands`
    /// so cold chats immediately surface every harness's full command/skill catalog.
    pub(super) fn spawn_record_live_commands(
        &self,
        owner: RuntimeOwner,
        binding_id: String,
        project_id: String,
    ) {
        let weak = std::sync::Arc::downgrade(&self.inner);
        let Some(hid) = self.harness_id_of(&binding_id) else {
            return;
        };
        self.inner.tokio.spawn(async move {
            for delay_ms in [150u64, 400, 1000] {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                if inner.record_live_commands(&owner, &hid, &project_id) {
                    let _ = inner.events.send(super::BackendEvent::CommandsChanged);
                    return;
                }
            }
        });
    }

    /// Waits briefly on a cold session for async command/skill catalogs (e.g. Codex `skills/list`),
    /// persists newly advertised commands off the UI thread, and fails closed if a previously-cached
    /// command/skill was still absent instead of leaking literal `/name` text.
    pub(super) async fn wait_and_record_slash_commands(
        &self,
        owner: &RuntimeOwner,
        binding_id: &str,
        project_id: &str,
        prompt_text: &str,
    ) -> AppResult<()> {
        let trimmed = prompt_text.trim_start();
        let Some(after_slash) = trimmed.strip_prefix('/') else {
            return Ok(());
        };
        let cmd_name = after_slash.split_whitespace().next().unwrap_or("");
        if cmd_name.eq_ignore_ascii_case("goal") {
            return Ok(());
        }
        let mut matched = false;
        for _ in 0..15 {
            if let Some(st) = self.inner.acp.available_commands(owner) {
                let list = st.snapshot();
                if list.find(list.revision, trimmed).is_some() {
                    matched = true;
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        }
        let harness_id = self.harness_id_of(binding_id);
        let was_in_draft = !matched
            && !cmd_name.is_empty()
            && harness_id.as_deref().is_some_and(|hid| {
                self.inner
                    .harnesses
                    .draft_commands(&self.inner.settings, hid, Some(project_id))
                    .iter()
                    .any(|v| {
                        v.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case(cmd_name))
                    })
            });
        if let Some(hid) = &harness_id {
            self.inner.record_live_commands(owner, hid, project_id);
        }
        if was_in_draft {
            return Err(sage_core::error::AppError::InvalidRequest(format!(
                "Command '/{cmd_name}' is not available in this session yet; retry once ready."
            )));
        }
        Ok(())
    }
}

impl RuntimeInner {
    fn record_live_commands(&self, owner: &RuntimeOwner, harness: &str, project_id: &str) -> bool {
        let Some(state) = self.acp.available_commands(owner) else {
            return false;
        };
        let list = state.snapshot();
        if list.commands.is_empty() {
            return false;
        }
        let _ = sage_harness_catalog::record_draft_commands(
            &self.settings,
            harness,
            Some(project_id),
            &list.commands,
        );
        true
    }
}

fn draft_dispatch_kind(value: &Value) -> Option<&str> {
    value
        .pointer("/dispatch/kind")
        .or_else(|| value.get("dispatch"))
        .and_then(Value::as_str)
}

fn draft_dispatch_is_panel(value: &Value) -> bool {
    value.get("panel").is_some()
        || draft_dispatch_kind(value) == Some("panel")
        || value.pointer("/dispatch/panel").is_some()
}

fn push_control(
    out: &mut Vec<SlashCommandEntry>,
    seen: &mut HashSet<String>,
    name: &str,
    control: NativeControl,
) {
    let Some((description, hint)) = cold_native_control_meta(control) else {
        return;
    };
    if seen.insert(name.to_ascii_lowercase()) {
        out.push(SlashCommandEntry {
            name: name.to_owned(),
            description: description.to_owned(),
            hint: hint.map(str::to_owned),
            source_label: Some("Built-in".to_owned()),
            is_sage_builtin: false,
            is_action: false,
            native_control: Some(control),
        });
    }
}

fn cold_native_control_meta(ctrl: NativeControl) -> Option<(&'static str, Option<&'static str>)> {
    match ctrl {
        NativeControl::GoalEditor => Some((
            "Set, pause, or clear a long-running goal",
            Some("<objective>"),
        )),
        NativeControl::ModelPicker => Some(("Choose harness model", None)),
        NativeControl::EffortPicker => Some(("Choose thinking effort", None)),
        NativeControl::AccessMenu => Some(("Choose access permissions", None)),
        NativeControl::NewChat => Some(("Start a fresh chat session", None)),
        _ => None,
    }
}

fn from_available_command(cmd: &AvailableCommand) -> SlashCommandEntry {
    let source_label = cmd.source_label.clone().or_else(|| {
        Some(match cmd.source {
            CommandSource::Builtin => "Built-in".to_owned(),
            CommandSource::Skill => "Skill".to_owned(),
            CommandSource::Plugin => "Plugin".to_owned(),
            CommandSource::Prompt => "Prompt".to_owned(),
            CommandSource::Extension => "Extension".to_owned(),
            CommandSource::Mcp => "MCP".to_owned(),
            CommandSource::Harness => "Harness".to_owned(),
        })
    });
    SlashCommandEntry {
        name: cmd.name.clone(),
        description: if cmd.description.is_empty() {
            "Harness command".to_owned()
        } else {
            cmd.description.clone()
        },
        hint: cmd.input_hint.clone(),
        source_label,
        is_sage_builtin: false,
        is_action: matches!(cmd.dispatch, CommandDispatch::Action),
        native_control: cmd.placement.control,
    }
}
