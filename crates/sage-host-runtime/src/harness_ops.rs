//! Composer slash-command catalog and live-command persistence.

use std::collections::HashSet;
use std::sync::Arc;

use sage_acp_core::{AvailableCommand, CommandDispatch, NativeControl};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::WireSlashCommandEntry;

use crate::harness_catalog_wire::{
    cold_native_control_meta, draft_dispatch_is_action, draft_dispatch_is_panel,
    from_available_command,
};
use crate::local_engine::LocalHostEngine;

pub use crate::harness_catalog_wire::SlashCommandEntry;

impl LocalHostEngine {
    pub fn live_commands_revision(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
    ) -> u64 {
        let (Some(pid), Some(cid), Some(sid), Some(epoch)) =
            (project_id, chat_id, session_id, runtime_epoch)
        else {
            return 0;
        };
        let (Ok(project_id), Ok(chat_id), Ok(session_id)) = (
            SageProjectId::parse(pid),
            SageChatId::parse(cid),
            SageAgentSessionId::parse(sid),
        ) else {
            return 0;
        };
        self.inner
            .acp
            .available_commands(&RuntimeOwner {
                project_id,
                chat_id,
                session_id,
                runtime_epoch: epoch,
            })
            .map_or(0, |state| state.snapshot().revision)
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

        if let (Some(pid), Some(cid), Some(sid), Some(epoch)) =
            (project_id, chat_id, session_id, runtime_epoch)
        {
            for cmd in self.raw_live_commands(pid, cid, sid, epoch) {
                if matches!(cmd.dispatch, CommandDispatch::Panel(_))
                    || cmd.placement.control == Some(NativeControl::McpPanel)
                {
                    continue;
                }
                if seen.insert(cmd.name.to_ascii_lowercase()) {
                    out.push(from_available_command(&cmd));
                }
            }
        }

        if out.is_empty() && !harness_id.is_empty() {
            for value in
                self.inner
                    .harnesses
                    .draft_commands(self.settings(), harness_id, project_id)
            {
                let Some(name) = value.get("name").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let native_control = value
                    .pointer("/placement/control")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<NativeControl>(v).ok());
                if draft_dispatch_is_panel(&value)
                    || native_control == Some(NativeControl::McpPanel)
                {
                    continue;
                }
                if !seen.insert(name.to_ascii_lowercase()) {
                    continue;
                }
                out.push(SlashCommandEntry {
                    name: name.to_owned(),
                    description: value
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Harness command")
                        .to_owned(),
                    hint: value
                        .get("inputHint")
                        .or_else(|| value.get("argumentHint"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    source_label: value
                        .get("sourceLabel")
                        .or_else(|| value.get("source"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    is_sage_builtin: false,
                    is_action: draft_dispatch_is_action(&value),
                    native_control,
                });
            }
            if let Some(table_fn) = sage_acp_service::known_commands(harness_id) {
                for (name, ctrl) in table_fn().native_controls() {
                    let Some((desc, hint)) = cold_native_control_meta(ctrl) else {
                        continue;
                    };
                    if seen.insert(name.to_ascii_lowercase()) {
                        out.push(SlashCommandEntry {
                            name: name.to_owned(),
                            description: desc.to_owned(),
                            hint: hint.map(str::to_owned),
                            source_label: Some("Built-in".to_owned()),
                            is_sage_builtin: false,
                            is_action: false,
                            native_control: Some(ctrl),
                        });
                    }
                }
            }
        }

        for (name, desc, hint, ctrl) in [
            (
                "goal",
                "Set, pause, or clear a long-running goal",
                Some("<objective>"),
                NativeControl::GoalEditor,
            ),
            (
                "model",
                "Choose harness model",
                None,
                NativeControl::ModelPicker,
            ),
            (
                "effort",
                "Choose thinking effort",
                None,
                NativeControl::EffortPicker,
            ),
            (
                "access",
                "Choose access permissions",
                None,
                NativeControl::AccessMenu,
            ),
        ] {
            if seen.insert(name.to_owned()) {
                out.push(SlashCommandEntry {
                    name: name.to_owned(),
                    description: desc.to_owned(),
                    hint: hint.map(str::to_owned),
                    source_label: Some("Built-in".to_owned()),
                    is_sage_builtin: false,
                    is_action: false,
                    native_control: Some(ctrl),
                });
            }
        }

        for (name, desc) in [
            ("new", "Start a new projectless chat"),
            ("plan", "Toggle plan mode"),
            ("changes", "Open workspace Changes diff lens"),
            ("overview", "Toggle the floating thread Overview popover"),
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

    fn raw_live_commands(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        runtime_epoch: RuntimeEpoch,
    ) -> Vec<AvailableCommand> {
        let (Ok(project_id), Ok(chat_id), Ok(session_id)) = (
            SageProjectId::parse(project_id),
            SageChatId::parse(chat_id),
            SageAgentSessionId::parse(session_id),
        ) else {
            return Vec::new();
        };
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        self.inner
            .acp
            .available_commands(&owner)
            .map(|state| state.snapshot().commands)
            .unwrap_or_default()
    }

    pub(crate) fn spawn_record_live_commands(
        &self,
        owner: RuntimeOwner,
        binding_id: String,
        project_id: String,
    ) {
        let weak = Arc::downgrade(&self.inner);
        let Some(hid) = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.binding_id.as_deref() == Some(binding_id.as_str()) || h.id == binding_id)
            .map(|h| h.id)
        else {
            return;
        };
        self.inner.tokio.spawn(async move {
            for delay_ms in [150u64, 400, 1000] {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                if let Some(st) = inner.acp.available_commands(&owner) {
                    let list = st.snapshot();
                    if !list.commands.is_empty() {
                        let _ = sage_harness_catalog::record_draft_commands(
                            &inner.settings,
                            &hid,
                            Some(&project_id),
                            &list.commands,
                        );
                        (inner.emit)(HostEvent::CommandsChanged);
                        return;
                    }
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
        let harness_id = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.binding_id.as_deref() == Some(binding_id) || h.id == binding_id)
            .map(|h| h.id);
        let was_in_draft = !matched
            && !cmd_name.is_empty()
            && harness_id.as_deref().is_some_and(|hid| {
                self.inner
                    .harnesses
                    .draft_commands(self.settings(), hid, Some(project_id))
                    .iter()
                    .any(|v| {
                        v.get("name")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case(cmd_name))
                    })
            });
        if let (Some(hid), Some(st)) = (
            harness_id.as_deref(),
            self.inner.acp.available_commands(owner),
        ) {
            let list = st.snapshot();
            if !list.commands.is_empty() {
                let _ = sage_harness_catalog::record_draft_commands(
                    self.settings(),
                    hid,
                    Some(project_id),
                    &list.commands,
                );
            }
        }
        if was_in_draft {
            return Err(AppError::InvalidRequest(format!(
                "Command '/{cmd_name}' is not available in this session yet; retry once ready."
            )));
        }
        Ok(())
    }
}
