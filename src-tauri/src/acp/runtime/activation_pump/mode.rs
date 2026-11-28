use sage_acp_protocol::intent::{ExternalId, ModelId};

/// How an activation opens its native session.
#[derive(Clone)]
pub(crate) enum ActivationMode {
    New {
        native_root: String,
        model: Option<ModelId>,
    },
    Resume {
        external_session_id: ExternalId,
        native_root: String,
        model: Option<ModelId>,
        /// Resume at this durably resolved native reply after an undo.
        rewind_at: Option<String>,
    },
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only tests activate through session/load so far")
    )]
    Load { external_session_id: ExternalId },
}
