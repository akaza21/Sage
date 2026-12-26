use super::super::CodexRuntime;
use crate::{
    request::{NativeProjectRoot, OutgoingRequest},
    state::{AdapterError, CodexAdapter},
};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, MessageFields, OrAdapterError};
use sage_acp_protocol::intent::ExternalId;

impl CodexRuntime {
    pub(super) fn start_session_command(
        &mut self,
        native_root: String,
        model: Option<ExternalId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.reset_session_model(model.clone());
        self.open_session_request(native_root, |adapter, id, root| {
            adapter.start(id, &root, model.as_ref())
        })
    }

    pub(super) fn resume_session_command(
        &mut self,
        external_session_id: ExternalId,
        native_root: String,
        model: Option<ExternalId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.reset_session_model(model.clone());
        self.open_session_request(native_root, |adapter, id, root| {
            adapter.resume(id, &external_session_id, &root, model.as_ref())
        })
    }

    fn open_session_request(
        &mut self,
        native_root: String,
        build: impl FnOnce(
            &mut CodexAdapter,
            u64,
            NativeProjectRoot,
        ) -> Result<OutgoingRequest, AdapterError>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let mut config = match self.mcp.codex_config().or_launch_unavailable()? {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        // L-S4: explicitly enable Codex's `update_plan` tool in real chat sessions
        // (isolated title requests disable it separately in `title_request/isolation.rs`).
        config
            .entry("tools.update_plan.enabled".to_owned())
            .or_insert_with(|| serde_json::json!(true));
        if config
            .object("mcp_servers")
            .is_some_and(|servers| servers.contains_key("sage-browser"))
        {
            config.insert(
                "features".into(),
                serde_json::json!({
                    "browser_use": false,
                    "browser_use_external": false,
                    "browser_use_full_cdp_access": false,
                    "browser_annotation_api": false,
                    "in_app_browser": false,
                    "computer_use": false
                }),
            );
        }
        self.request(|adapter, id| {
            let root = adapter.project_root(native_root)?;
            let request = build(adapter, id, root)?;
            Ok(request.with_config(serde_json::Value::Object(config))?)
        })
    }
}
