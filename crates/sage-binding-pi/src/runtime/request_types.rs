use sage_acp_core::{AdapterRuntimeError, EgressResolution};
use sage_acp_protocol::intent::ExternalId;

use crate::Request;

pub(in crate::runtime) struct Reservation {
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) request: Request,
    pub(in crate::runtime) queued: bool,
}

pub(in crate::runtime) struct ThinkingRequest {
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) session: Option<ExternalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum DenyStage {
    Prepared,
    Committed,
    Queued,
    Written,
}

impl DenyStage {
    pub(in crate::runtime) fn commit(&mut self) {
        if *self == Self::Prepared {
            *self = Self::Committed;
        }
    }

    pub(in crate::runtime) fn resolve(
        &mut self,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        *self = match (*self, resolution) {
            (Self::Committed | Self::Queued, EgressResolution::Queued) => Self::Queued,
            (Self::Queued | Self::Written, EgressResolution::Written) => Self::Written,
            _ => return Err(AdapterRuntimeError::EgressIntent),
        };
        Ok(())
    }
}

pub(in crate::runtime) struct DenyIntent {
    pub(in crate::runtime) request_id: ExternalId,
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) stage: DenyStage,
    pub(in crate::runtime) releases: bool,
}

impl DenyIntent {
    pub(in crate::runtime) fn new(request_id: ExternalId, releases: bool) -> Self {
        Self {
            request_id,
            command_id: String::new(),
            stage: DenyStage::Prepared,
            releases,
        }
    }
}
