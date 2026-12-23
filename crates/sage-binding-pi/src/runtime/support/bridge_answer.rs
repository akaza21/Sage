use super::{super::PiRuntime, bridge::reply};
use crate::bridge::{Refusal, files};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken};
use sage_acp_protocol::{
    contract::{SafeText, SageServerRequestId},
    intent::AlwaysAllowScope,
    permissions::PermissionDecision,
};

const SESSION_SCOPE: &str = "session";

pub(super) fn session_scope(
    prepared: &files::Prepared,
) -> Result<AlwaysAllowScope, AdapterRuntimeError> {
    let what = match prepared {
        files::Prepared::Shell(_) => "this command",
        _ => "this same request",
    };
    Ok(AlwaysAllowScope {
        id: SafeText::new("alwaysScopeId", SESSION_SCOPE)
            .map_err(|_| AdapterRuntimeError::Frame)?,
        label: SafeText::new(
            "alwaysScopeLabel",
            format!("Yes, and don't ask again for {what} this session"),
        )
        .map_err(|_| AdapterRuntimeError::Frame)?,
    })
}

impl PiRuntime {
    pub(in crate::runtime) fn bridge_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: &PermissionDecision,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let Some(pending) = self
            .bridge
            .as_mut()
            .and_then(|b| b.pending.as_mut())
            .filter(|p| p.request_id == request_id.as_str())
        else {
            return Ok(None);
        };
        if pending.approved || !self.translator.permission_waiting_for(request_id.as_str()) {
            return Err(AdapterRuntimeError::LaterPermissionMiss);
        }
        let standing = match decision {
            PermissionDecision::AllowOnce | PermissionDecision::Deny(_) => None,
            PermissionDecision::AllowAlways(scope)
                if pending.same_request.is_some()
                    && scope
                        .as_ref()
                        .is_none_or(|scope| scope.as_str() == SESSION_SCOPE) =>
            {
                pending.same_request
            }
            _ => return Err(AdapterRuntimeError::UnsupportedCommand),
        };
        let allowed = decision.resolves_allowed();
        pending.approved = allowed;
        let tool_id = pending.prepared.tool_id().to_owned();
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.standing.extend(standing);
            if !allowed {
                bridge.declined.insert(tool_id);
            }
        }
        if !allowed
            && let Some(deny) = self
                .deny
                .as_mut()
                .filter(|deny| deny.request_id.as_str() == request_id.as_str())
        {
            deny.releases = true;
        }
        self.translator.take_pending_ui();
        let refusal = decision.deny_reason().map_or_else(
            || Refusal::Denied.message().to_owned(),
            |reason| format!("{}. The user said:\n{reason}", Refusal::Denied.message()),
        );
        let response = reply(
            request_id.as_str(),
            if allowed { "approved" } else { &refusal },
            EgressToken::protocol_notification(),
        )?;
        sage_acp_core::resolve_later_permission(request_id, decision, Some(response))
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)
    }

    pub(in crate::runtime) fn resolve_bridge_egress(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(bridge) = self.bridge.as_mut() else {
            return Ok(());
        };
        if let Some(id) = token.allow_request()
            && let Some(pending) = bridge.pending.as_mut().filter(|p| p.request_id == id)
        {
            if resolution == EgressResolution::Written {
                pending.written = true;
                if !matches!(pending.prepared, files::Prepared::Edit(_)) {
                    let tool_id = pending.prepared.tool_id().to_owned();
                    bridge.start_tool(tool_id);
                    return Ok(());
                }
            }
            if matches!(
                resolution,
                EgressResolution::QueueRejected
                    | EgressResolution::WriteZeroBytes
                    | EgressResolution::DeliveryUnknown
            ) {
                bridge.pending = None;
            }
        }
        if let Some((id, _)) = token.deny_request()
            && bridge.pending.as_ref().is_some_and(|p| p.request_id == id)
        {
            bridge.pending = None;
        }
        Ok(())
    }
}
