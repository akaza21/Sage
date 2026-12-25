use crate::transport::{FrameWriteOutcome, OutboundFrame};
use sage_acp_protocol::{
    contract::{
        RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
    },
    intent::{ExternalId, ModelId},
};

#[derive(Clone)]
pub enum ActivationMode {
    New {
        native_root: String,
        model: Option<ModelId>,
    },
    Resume {
        external_session_id: ExternalId,
        native_root: String,
        model: Option<ModelId>,
        rewind_at: Option<String>,
    },
    Load {
        external_session_id: ExternalId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTurnIntent {
    pub turn_id: SageTurnId,
    pub external_turn_id: Option<ExternalId>,
    pub client_message_id: RequiredText<512>,
}

impl ActiveTurnIntent {
    pub fn store_minted(
        turn_id: SageTurnId,
    ) -> Result<Self, sage_acp_protocol::contract::ContractError> {
        let client_message_id = RequiredText::new("clientMessageId", turn_id.as_str().to_owned())?;
        Ok(Self {
            turn_id,
            external_turn_id: None,
            client_message_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PumpIntent {
    pub binding_digest: [u8; 32],
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub external_session_id: ExternalId,
    pub runtime_epoch: RuntimeEpoch,
    pub active_turn: ActiveTurnIntent,
}

pub trait EgressTransport {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome;
}

impl EgressTransport for crate::process::StdinEndpoint {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        self.write_frame(frame)
    }
}

sage_core::text_enum! {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ActivityRole {
        Root => "root",
        Fork => "fork",
        Child => "child",
        Unknown => "unknown",
    }
}
