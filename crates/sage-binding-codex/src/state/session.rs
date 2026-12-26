use super::super::request::{NativeProjectRoot, initialized_notification};
use super::{
    AdapterError, CodexAdapter, ExternalId, ExternalKind, OutgoingRequest, RequestKind,
    ScopedExternalId,
};
use serde_json::json;

use sage_acp_protocol::{contract::RequiredText, intent::ModelId};

impl CodexAdapter {
    pub(crate) fn thread_session_id(&self, value: &str) -> Result<ScopedExternalId, AdapterError> {
        self.expect_thread(value)?;
        Ok(self.scoped(ExternalKind::Session, self.thread()?))
    }

    pub fn project_root(&self, value: String) -> Result<NativeProjectRoot, AdapterError> {
        Ok(NativeProjectRoot::new(self.platform, value)?)
    }

    pub fn initialize(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        if self.negotiated.is_some() || self.awaits(RequestKind::Initialize) {
            return Err(AdapterError::AlreadyInitialized);
        }
        self.reserve(OutgoingRequest::initialize(id)?)
    }

    pub fn initialized(&self) -> Result<Vec<u8>, AdapterError> {
        self.require_method(|_| true)?;
        Ok(initialized_notification())
    }

    pub fn start(
        &mut self,
        id: u64,
        root: &NativeProjectRoot,
        model: Option<&ModelId>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.new_session)?;
        self.open(root, OutgoingRequest::start(id, root, model)?)
    }

    pub fn resume(
        &mut self,
        id: u64,
        external_thread_id: &ExternalId,
        root: &NativeProjectRoot,
        model: Option<&ModelId>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.resume_session)?;
        let request = OutgoingRequest::resume(id, external_thread_id, root, model)?;
        self.open(root, request)
    }

    fn open(
        &mut self,
        root: &NativeProjectRoot,
        request: OutgoingRequest,
    ) -> Result<OutgoingRequest, AdapterError> {
        let request = self.reserve(request)?;
        self.native_root = Some(root.clone());
        self.skills_root(root.as_str());
        Ok(request)
    }

    pub fn read(
        &mut self,
        id: u64,
        external_thread_id: &ExternalId,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.load_session)?;
        self.reserve(OutgoingRequest::read(id, external_thread_id)?)
    }

    pub fn models(
        &mut self,
        id: u64,
        cursor: Option<&RequiredText<512>>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.model_change_during_turn)?;
        self.reserve(OutgoingRequest::models(id, cursor)?)
    }

    pub fn cancel(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.cancel)?;
        let thread = self.thread()?;
        let turn = self.active_turn_id()?;
        let request = self.reserve(OutgoingRequest::interrupt(id, &thread, &turn)?)?;
        if let Some(active) = &mut self.active_turn {
            active.user_stop = true;
        }
        Ok(request)
    }

    pub fn close(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.close_session)?;
        let thread = self.thread()?;
        self.reserve(OutgoingRequest::on_thread(
            id,
            RequestKind::Unsubscribe,
            &thread,
            json!({}),
        )?)
    }
}
