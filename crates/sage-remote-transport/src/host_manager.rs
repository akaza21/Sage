//! `HostManager`: `HostInstanceId`-keyed deduplication across SSH + Tailscale
//! routes, `HostIdentityMismatch` abort, and loopback fallback refusal.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind};

use crate::route_manager::{RouteDialer, RouteSelector, validate_remote_route};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRecord {
    pub host_id: HostInstanceId,
    pub display_name: String,
    pub routes: Vec<RouteKind>,
    pub last_working_route: Option<RouteKind>,
    pub state: HostConnectionState,
    pub os: Option<RemoteOsKind>,
    pub arch: Option<RemoteArch>,
    pub always_on: bool,
}

impl HostRecord {
    pub fn merge_route(&mut self, route: RouteKind) -> Result<(), HostConnectError> {
        validate_remote_route(&route)?;
        if !self.routes.contains(&route) {
            self.routes.push(route);
            self.routes
                .sort_by_key(|b| std::cmp::Reverse(b.priority_rank()));
        }
        Ok(())
    }

    pub fn highest_priority_route(&self) -> Option<&RouteKind> {
        self.routes.iter().max_by_key(|r| r.priority_rank())
    }
}

#[derive(Default)]
pub struct HostManager {
    records: Mutex<HashMap<HostInstanceId, HostRecord>>,
    pending_routes: Mutex<HashMap<String, Vec<RouteKind>>>,
    selector: RouteSelector,
}

#[derive(Debug, Clone)]
pub struct HandshakeHostInfo {
    pub pending_key: Option<String>,
    pub expected_host_id: Option<HostInstanceId>,
    pub ack_host_id: HostInstanceId,
    pub display_name: String,
    pub active_route: RouteKind,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub always_on: bool,
}

impl HostManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_pending_route(
        &self,
        pending_key: &str,
        route: RouteKind,
    ) -> Result<(), HostConnectError> {
        validate_remote_route(&route)?;
        let mut guard = self
            .pending_routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let list = guard.entry(pending_key.to_owned()).or_default();
        if !list.contains(&route) {
            list.push(route);
            list.sort_by_key(|b| std::cmp::Reverse(b.priority_rank()));
        }
        Ok(())
    }

    pub fn register_host_route(
        &self,
        host_id: HostInstanceId,
        display_name: impl Into<String>,
        route: RouteKind,
    ) -> Result<HostRecord, HostConnectError> {
        validate_remote_route(&route)?;
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        let name = display_name.into();
        let entry = records.entry(host_id).or_insert_with(|| HostRecord {
            host_id,
            display_name: name.clone(),
            routes: Vec::new(),
            last_working_route: None,
            state: HostConnectionState::Disconnected,
            os: None,
            arch: None,
            always_on: true,
        });
        if !name.is_empty() {
            entry.display_name = name;
        }
        entry.merge_route(route)?;
        Ok(entry.clone())
    }

    pub fn merge_on_handshake(
        &self,
        info: HandshakeHostInfo,
    ) -> Result<HostRecord, HostConnectError> {
        if let Some(expected) = info.expected_host_id
            && expected != info.ack_host_id
        {
            return Err(HostConnectError::HostIdentityMismatch);
        }
        validate_remote_route(&info.active_route)?;

        let pending = info.pending_key.as_deref().and_then(|k| {
            self.pending_routes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(k)
        });

        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        let record = records
            .entry(info.ack_host_id)
            .or_insert_with(|| HostRecord {
                host_id: info.ack_host_id,
                display_name: info.display_name.clone(),
                routes: Vec::new(),
                last_working_route: None,
                state: HostConnectionState::Disconnected,
                os: Some(info.os),
                arch: Some(info.arch),
                always_on: info.always_on,
            });
        if !info.display_name.is_empty() {
            record.display_name = info.display_name;
        }
        record.os = Some(info.os);
        record.arch = Some(info.arch);
        record.always_on = info.always_on;
        record.merge_route(info.active_route.clone())?;
        if let Some(extra) = pending {
            for r in extra {
                record.merge_route(r)?;
            }
        }
        record.last_working_route = Some(info.active_route.clone());
        record.state = HostConnectionState::Connected {
            active_route: info.active_route,
            rtt_ms: None,
        };
        Ok(record.clone())
    }

    pub async fn connect_host<T: Send + 'static>(
        &self,
        host_id: HostInstanceId,
        dialer: Arc<dyn RouteDialer<T>>,
    ) -> Result<(HostRecord, T), HostConnectError> {
        let (routes, last_working) = {
            let records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            let rec = records
                .get(&host_id)
                .ok_or_else(|| HostConnectError::Transport("unknown host id".into()))?;
            (rec.routes.clone(), rec.last_working_route.clone())
        };
        let (chosen_route, ack_id, handle) = self
            .selector
            .race_connect(&routes, last_working.as_ref(), Some(host_id), dialer)
            .await?;

        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        let rec = records.get_mut(&ack_id).ok_or_else(|| {
            HostConnectError::Transport("host record removed during connect".into())
        })?;
        rec.last_working_route = Some(chosen_route.clone());
        rec.state = HostConnectionState::Connected {
            active_route: chosen_route,
            rtt_ms: None,
        };
        Ok((rec.clone(), handle))
    }

    pub fn list_hosts(&self) -> Vec<HostRecord> {
        let mut list: Vec<HostRecord> = self
            .records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        list.sort_by_key(|a| a.host_id);
        list
    }

    pub fn get_host(&self, host_id: HostInstanceId) -> Option<HostRecord> {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&host_id)
            .cloned()
    }
}
