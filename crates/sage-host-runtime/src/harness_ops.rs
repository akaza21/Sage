//! Composer slash-command catalog and live-command persistence.

use std::collections::HashSet;
use std::sync::Arc;

use sage_acp_core::{CommandDispatch, CommandList, NativeControl};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::WireSlashCommandEntry;
use serde_json::Value;

use crate::harness_catalog_wire::{
    cold_native_control_meta, draft_dispatch_is_action, draft_dispatch_is_panel,
    from_available_command,
};
use crate::local_engine::{EngineInner, LocalHostEngine};

pub use crate::harness_catalog_wire::SlashCommandEntry;

impl LocalHostEngine {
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
                    .draft_commands(self.settings(), harness_id, project_id)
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
                    is_action: draft_dispatch_is_action(&value),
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

    pub(crate) fn slash_catalog_wire(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
        harness_id: &str,
    ) -> Vec<WireSlashCommandEntry> {
        self.slash_commands_for_composer(project_id, chat_id, session_id, runtime_epoch, harness_id)
            .into_iter()
            .map(|e| WireSlashCommandEntry {
                name: e.name,
                description: e.description,
                hint: e.hint,
                source_label: e.source_label,
                is_sage_builtin: e.is_sage_builtin,
                is_action: e.is_action,
                native_control: e
                    .native_control
                    .and_then(|c| serde_json::to_value(c).ok())
                    .and_then(|v| v.as_str().map(str::to_owned)),
            })
            .collect()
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

    pub(crate) fn spawn_record_live_commands(
        &self,
        owner: RuntimeOwner,
        binding_id: String,
        project_id: String,
    ) {
        let weak = Arc::downgrade(&self.inner);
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
                    (inner.emit)(HostEvent::CommandsChanged);
                    return;
                }
            }
        });
    }

    pub(crate) async fn wait_and_record_slash_commands(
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
                    .draft_commands(self.settings(), hid, Some(project_id))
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
            return Err(AppError::InvalidRequest(format!(
                "Command '/{cmd_name}' is not available in this session yet; retry once ready."
            )));
        }
        Ok(())
    }
}

impl EngineInner {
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
