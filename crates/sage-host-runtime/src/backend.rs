//! `HostBackend` async trait and zero-overhead `InProcessHostBackend`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use sage_host_protocol::event::SequencedHostEvent;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use tokio::sync::broadcast;

use crate::local_engine::LocalHostEngine;

pub use crate::engine_state_types::{HostRunMode, TerminalStreamEvent};

pub type HostBackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait HostBackend: Send + Sync + 'static {
    fn host_id(&self) -> HostId;
    fn host_instance_id(&self) -> HostInstanceId;
    fn subscribe(&self) -> broadcast::Receiver<SequencedHostEvent>;

    fn call<'a>(
        &'a self,
        client_id: &'a str,
        req: HostRequest,
    ) -> HostBackendFuture<'a, Result<HostResponse, HostRpcError>>;

    fn disconnect_client<'a>(&'a self, client_id: &'a str) -> HostBackendFuture<'a, ()>;

    fn subscribe_terminal(&self, handle: u64) -> Option<broadcast::Receiver<TerminalStreamEvent>>;

    fn add_terminal_credit(&self, handle: u64, add_bytes: u32) -> Result<(), HostRpcError>;
}

#[derive(Clone)]
pub struct InProcessHostBackend {
    engine: Arc<LocalHostEngine>,
}

impl InProcessHostBackend {
    pub fn new(engine: Arc<LocalHostEngine>) -> Self {
        Self { engine }
    }

    pub fn engine(&self) -> &Arc<LocalHostEngine> {
        &self.engine
    }
}

impl HostBackend for InProcessHostBackend {
    fn host_id(&self) -> HostId {
        HostId::Local
    }

    fn host_instance_id(&self) -> HostInstanceId {
        self.engine.host_instance_id()
    }

    fn subscribe(&self) -> broadcast::Receiver<SequencedHostEvent> {
        self.engine.subscribe()
    }

    fn call<'a>(
        &'a self,
        client_id: &'a str,
        req: HostRequest,
    ) -> HostBackendFuture<'a, Result<HostResponse, HostRpcError>> {
        Box::pin(async move { self.engine.dispatch(client_id, req).await })
    }

    fn disconnect_client<'a>(&'a self, client_id: &'a str) -> HostBackendFuture<'a, ()> {
        Box::pin(async move {
            self.engine.disconnect_client(client_id);
        })
    }

    fn subscribe_terminal(&self, handle: u64) -> Option<broadcast::Receiver<TerminalStreamEvent>> {
        self.engine.subscribe_terminal(handle)
    }

    fn add_terminal_credit(&self, handle: u64, add_bytes: u32) -> Result<(), HostRpcError> {
        self.engine.add_terminal_credit(handle, add_bytes)
    }
}
