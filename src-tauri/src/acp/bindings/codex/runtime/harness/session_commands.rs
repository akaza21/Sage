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
        let config = self
            .mcp
            .codex_config()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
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
