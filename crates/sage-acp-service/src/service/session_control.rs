use super::*;
use sage_acp_core::{NativeRpcIntent, NativeRpcReply, NativeRpcRequest};
use sage_acp_protocol::{
    contract::SafeText, scheduler::RuntimeOwner, session_control::SessionControl,
};
use sage_acp_runtime::{HostError, RuntimeHost};

impl AcpService {
    pub fn control_session(
        &self,
        owner: RuntimeOwner,
        control: SessionControl,
    ) -> Result<Option<SafeText<512>>, SessionControlError> {
        controlled(self.session_control_reply(owner, control))
    }

    /// Asks the running session that last started with this binding. `None` when there is none.
    pub fn control_binding(
        &self,
        binding_id: &str,
        control: SessionControl,
    ) -> Option<Result<NativeRpcReply, SessionControlError>> {
        let owner = self.latest_live_owner(|owner| {
            session::binding_of(&self.database, owner).as_deref() == Some(binding_id)
        })?;
        Some(self.session_control_reply(owner, control))
    }

    pub(in crate::service) fn session_control_reply(
        &self,
        owner: RuntimeOwner,
        control: SessionControl,
    ) -> Result<NativeRpcReply, SessionControlError> {
        let abandons = control.abandons_at_deadline();
        let host = self
            .host_for(&owner)
            .map_err(|_| SessionControlError::Unavailable)?;
        match self.native_rpc(&owner, &host, NativeRpcRequest::Control(control), abandons) {
            Ok(NativeRpcReply::ControlRefused(reason)) => Err(SessionControlError::Refused(reason)),
            Ok(NativeRpcReply::Rejected) => Err(SessionControlError::Refused(None)),
            Ok(reply) => Ok(reply),
            Err(HostError::Intent | HostError::State) => Err(SessionControlError::Unavailable),
            Err(HostError::Deadline) if abandons => Err(SessionControlError::Late),
            Err(_) => Err(SessionControlError::RecoveryRequired(None)),
        }
    }

    pub(super) fn native_rpc(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        request: NativeRpcRequest,
        abandons: bool,
    ) -> Result<NativeRpcReply, HostError> {
        host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request,
        })
        .inspect_err(|error| {
            if needs_recovery(error, abandons) {
                self.retain_config_effect_recovery(owner.clone(), Arc::clone(host));
            }
        })
    }
}

pub(super) fn controlled(
    reply: Result<NativeRpcReply, SessionControlError>,
) -> Result<Option<SafeText<512>>, SessionControlError> {
    match reply? {
        NativeRpcReply::Controlled(summary) => Ok(summary),
        _ => Err(SessionControlError::RecoveryRequired(None)),
    }
}

pub(super) fn needs_recovery(error: &HostError, abandons: bool) -> bool {
    match error {
        HostError::Unavailable
        | HostError::Closed
        | HostError::DeliveryUnknown
        | HostError::RecoveryRequired => true,
        HostError::Deadline => !abandons,
        _ => false,
    }
}
