impl crate::ActivatedSession {
    pub fn for_test(
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
        binding_digest: [u8; 32],
        external_session_id: sage_acp_protocol::intent::ExternalId,
        capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1,
    ) -> Self {
        Self {
            binding_digest,
            owner,
            external_session_id,
            capabilities,
            models: Vec::new(),
            next_model_cursor: None,
        }
    }
}
