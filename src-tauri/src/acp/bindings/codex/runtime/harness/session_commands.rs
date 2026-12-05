use super::super::CodexRuntime;
use crate::acp::bindings::{
    adapter::{AdapterEgress, AdapterRuntimeError},
    codex::state::CodexAdapter,
};
use sage_acp_protocol::intent::ExternalId;

impl CodexRuntime {
    pub(super) fn start_session_command(
        &mut self,
        native_root: String,
        model: Option<ExternalId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.reset_session_model(model.clone());
        self.begin_new_thread();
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
            crate::acp::bindings::codex::request::NativeProjectRoot,
        ) -> Result<
            crate::acp::bindings::codex::request::OutgoingRequest,
            crate::acp::bindings::codex::state::AdapterError,
        >,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let mut config = self
            .mcp
            .codex_config()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        if let Some(serde_json::Value::Object(map)) = config.as_mut()
            && map
                .get("mcp_servers")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|servers| servers.contains_key("sage-browser"))
        {
            map.insert(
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
            match config {
                Some(config) => request.with_config(config).map_err(Into::into),
                None => Ok(request),
            }
        })
    }
}
