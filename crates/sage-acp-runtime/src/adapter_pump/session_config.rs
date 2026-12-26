use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressTransport, FrameWriteOutcome,
    HarnessAdapter, NativeRpcRequest, ResourceMapper,
};
use sage_acp_protocol::session_config::ConfigIntent;

use super::{AdapterPump, batch_journal::AdapterBatchJournal};
use crate::HostError;

pub(crate) fn poll_title(
    adapter: &mut impl HarnessAdapter,
    cancel: bool,
    transport: &mut impl EgressTransport,
) -> Result<bool, HostError> {
    if adapter.title_requires_teardown() {
        return Err(HostError::RecoveryRequired);
    }
    if cancel {
        adapter.cancel_title();
    }
    for _ in 0..4 {
        let Some(egress) = adapter.poll_title() else {
            break;
        };
        match write_egress(adapter, transport, egress) {
            Ok(()) | Err(HostError::Unavailable) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(adapter.title_pending())
}

pub(crate) fn offer<A: HarnessAdapter>(
    adapter: &mut A,
    transport: &mut impl EgressTransport,
    ask: impl FnOnce(&mut A) -> Result<Option<AdapterEgress>, AdapterRuntimeError>,
) {
    if let Ok(Some(egress)) = ask(adapter) {
        let _ = write_egress(adapter, transport, egress);
    }
}

pub(crate) fn hydrate_model_config(
    adapter: &mut impl HarnessAdapter,
    transport: &mut impl EgressTransport,
) {
    offer(adapter, transport, HarnessAdapter::discover_commands);
    offer(adapter, transport, HarnessAdapter::model_config_hydration);
}

fn write_egress(
    adapter: &mut impl HarnessAdapter,
    transport: &mut impl EgressTransport,
    egress: AdapterEgress,
) -> Result<(), HostError> {
    let outcome = transport.write(egress.frame());
    let resolution = EgressResolution::from(outcome);
    adapter
        .resolve_egress(egress.into_token(), resolution)
        .map_err(|_| HostError::RecoveryRequired)?;
    match outcome {
        FrameWriteOutcome::Complete => Ok(()),
        FrameWriteOutcome::ZeroByteFailure => Err(HostError::Unavailable),
        FrameWriteOutcome::DeliveryUnknown { .. } => Err(HostError::DeliveryUnknown),
    }
}

pub(crate) fn write_native_rpc(
    adapter: &mut impl HarnessAdapter,
    transport: &mut impl EgressTransport,
    request: &NativeRpcRequest,
    frame_aligned: bool,
) -> Result<(), HostError> {
    let needs_alignment = match request {
        NativeRpcRequest::Read(_) | NativeRpcRequest::ForkSession => true,
        NativeRpcRequest::Control(control) => control.may_read_history(),
        _ => false,
    };
    if needs_alignment && !frame_aligned {
        return Err(HostError::State);
    }
    let refused = |error| match error {
        AdapterRuntimeError::BatchCount => HostError::Capacity,
        _ => HostError::Intent,
    };
    let stale = |_| HostError::Intent;
    let egress = match request {
        NativeRpcRequest::RefreshCommands => return Err(HostError::State),
        NativeRpcRequest::Goal(action) => {
            if adapter.prepare_goal_command(action).map_err(stale)? {
                return Ok(());
            }
            adapter.mutate_goal(action.clone()).map_err(stale)?
        }
        NativeRpcRequest::UsageRead => adapter.read_usage().map_err(stale)?,
        NativeRpcRequest::Read(read) => adapter.native_read(read).map_err(stale)?,
        NativeRpcRequest::BackgroundTerminals(action) => {
            adapter.background_terminals(action).map_err(stale)?
        }
        NativeRpcRequest::ForkSession => adapter.fork_session().map_err(refused)?,
        NativeRpcRequest::ReleaseFork { fork, committed } => {
            match adapter.release_fork(fork, *committed).map_err(stale)? {
                Some(egress) => egress,
                None => return Ok(()),
            }
        }
        NativeRpcRequest::Control(control) => {
            if adapter.answered_control(control) {
                return Ok(());
            }
            adapter.session_control(control).map_err(refused)?
        }
    };
    write_egress(adapter, transport, egress)
}

pub(crate) fn write_config(
    adapter: &mut impl HarnessAdapter,
    transport: &mut impl EgressTransport,
    intent: &ConfigIntent,
) -> Result<(), HostError> {
    let Some(egress) = adapter.configure(intent).map_err(|_| HostError::Intent)? else {
        return Ok(());
    };
    write_egress(adapter, transport, egress)
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(crate) fn poll_title(
        &mut self,
        cancel: bool,
        transport: &mut impl EgressTransport,
    ) -> Result<bool, HostError> {
        if self.teardown {
            return Err(HostError::RecoveryRequired);
        }
        poll_title(&mut self.adapter, cancel, transport).inspect_err(|_| self.teardown = true)
    }
    pub(crate) fn title_started(&mut self) {
        if !self.teardown {
            self.adapter.title_started(&self.intent);
        }
    }
    pub(crate) fn title_poll_after(&self) -> Option<std::time::Duration> {
        self.adapter.title_poll_after()
    }

    pub fn write_session_config(
        &mut self,
        transport: &mut impl EgressTransport,
        intent: &ConfigIntent,
    ) -> Result<(), HostError> {
        self.ensure_live()
            .map_err(|_| HostError::RecoveryRequired)?;
        write_config(&mut self.adapter, transport, intent)
    }
    pub(crate) fn write_native_rpc(
        &mut self,
        transport: &mut impl EgressTransport,
        request: &NativeRpcRequest,
    ) -> Result<(), HostError> {
        self.ensure_live()
            .map_err(|_| HostError::RecoveryRequired)?;
        write_native_rpc(
            &mut self.adapter,
            transport,
            request,
            self.decoder.is_frame_aligned(),
        )
    }
}
