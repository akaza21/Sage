use std::{
    sync::{Arc, Condvar, Mutex},
    time::Instant,
};

use sage_acp_protocol::intent::BindingId;
use sage_binding_codex::CodexDiscoveryRunError;
use sage_core::sync::lock;

use super::cache::CacheScope;
use crate::ipc::CodexDiscoveryResponse;

type Outcome = Result<CodexDiscoveryResponse, CodexDiscoveryRunError>;

pub(super) struct DiscoveryFlight {
    refresh: bool,
    scope: CacheScope,
    binding_id: BindingId,
    result: Mutex<Option<Outcome>>,
    changed: Condvar,
}

impl DiscoveryFlight {
    pub(super) fn new(refresh: bool, scope: CacheScope, binding_id: BindingId) -> Arc<Self> {
        Arc::new(Self {
            refresh,
            scope,
            binding_id,
            result: Mutex::new(None),
            changed: Condvar::new(),
        })
    }

    pub(super) fn is_active(&self) -> bool {
        lock(&self.result).is_none()
    }

    pub(super) fn answers(&self, other: &Self) -> bool {
        self.refresh == other.refresh
            && self.scope.same_root(&other.scope)
            && self.binding_id == other.binding_id
            && self.is_active()
    }

    pub(super) fn complete(&self, outcome: Outcome) {
        lock(&self.result).get_or_insert(outcome);
        self.changed.notify_all();
    }

    pub(super) fn wait_until(&self, deadline: Instant) -> Outcome {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let (result, _) = self
            .changed
            .wait_timeout_while(lock(&self.result), remaining, |result| result.is_none())
            .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
        result
            .clone()
            .unwrap_or(Err(CodexDiscoveryRunError::Timeout))
    }
}
