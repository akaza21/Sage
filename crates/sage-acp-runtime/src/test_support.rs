#[cfg(test)]
pub(crate) mod live_capacity;
#[cfg(test)]
pub(crate) mod normalizer;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod stub_engine;

#[cfg(any(test, feature = "test-support"))]
impl crate::ActivatedSession {
    pub fn for_test(
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
        binding_digest: [u8; 32],
        external_session_id: sage_acp_protocol::intent::ExternalId,
        capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1,
    ) -> Self {
        Self {
            binding_digest,
            project_id: owner.project_id,
            chat_id: owner.chat_id,
            session_id: owner.session_id,
            external_session_id,
            runtime_epoch: owner.runtime_epoch,
            capabilities,
            models: Vec::new(),
            next_model_cursor: None,
        }
    }
}
