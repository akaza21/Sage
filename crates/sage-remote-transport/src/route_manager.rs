//! `RouteSelector`: `TailscaleServeWss > TailscaleSsh > DirectSsh` priority,
//! last-working-first, bounded parallel route racing (`#62693`), `5s` upgrade
//! hysteresis, `HostIdentityMismatch` abort, and strict refusal of loopback fallback.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectError, RouteKind, is_loopback_name};
use tokio::task::JoinSet;

use crate::TransportError;

pub const UPGRADE_HYSTERESIS: Duration = Duration::from_secs(5);
pub const MAX_PARALLEL_ROUTE_RACES: usize = 4;

pub type RouteDialFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, TransportError>> + Send + 'a>>;

pub trait RouteDialer<T>: Send + Sync {
    fn dial_route<'a>(&'a self, route: &'a RouteKind) -> RouteDialFuture<'a, (HostInstanceId, T)>;
}

pub fn validate_remote_route(route: &RouteKind) -> Result<(), HostConnectError> {
    route
        .validate()
        .map_err(|e| HostConnectError::Transport(e.to_string()))?;
    match route {
        RouteKind::TailscaleServeWss { url } => {
            if let Ok(parsed) = url::Url::parse(url)
                && parsed.host_str().is_some_and(is_loopback_name)
            {
                return Err(HostConnectError::LoopbackRefused);
            }
        }
        RouteKind::TailscaleSsh { target } | RouteKind::DirectSsh { target } => {
            if target.is_loopback_host() {
                return Err(HostConnectError::LoopbackRefused);
            }
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct UpgradeHysteresis {
    candidate: Option<(RouteKind, Instant)>,
}

impl UpgradeHysteresis {
    pub fn reset(&mut self) {
        self.candidate = None;
    }

    pub fn observe_healthy(
        &mut self,
        active: &RouteKind,
        candidate: &RouteKind,
        now: Instant,
    ) -> bool {
        if candidate.priority_rank() <= active.priority_rank() {
            self.candidate = None;
            return false;
        }
        match &self.candidate {
            Some((prev, since)) if prev == candidate => {
                now.duration_since(*since) >= UPGRADE_HYSTERESIS
            }
            _ => {
                self.candidate = Some((candidate.clone(), now));
                false
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct RouteSelector;

impl RouteSelector {
    pub fn validate_routes(routes: &[RouteKind]) -> Result<Vec<RouteKind>, HostConnectError> {
        if routes.is_empty() {
            return Err(HostConnectError::LoopbackRefused);
        }
        let mut valid = Vec::with_capacity(routes.len());
        for route in routes {
            validate_remote_route(route)?;
            if !valid.contains(route) {
                valid.push(route.clone());
            }
        }
        Ok(valid)
    }

    pub fn order_routes(
        &self,
        routes: &[RouteKind],
        last_working: Option<&RouteKind>,
    ) -> Result<Vec<RouteKind>, HostConnectError> {
        let mut valid = Self::validate_routes(routes)?;
        valid.sort_by_key(|b| std::cmp::Reverse(b.priority_rank()));
        if let Some(last) = last_working
            && let Some(pos) = valid.iter().position(|r| r == last)
        {
            let chosen = valid.remove(pos);
            valid.insert(0, chosen);
        }
        Ok(valid)
    }

    pub async fn race_connect<T: Send + 'static>(
        &self,
        routes: &[RouteKind],
        last_working: Option<&RouteKind>,
        expected_host_id: Option<HostInstanceId>,
        dialer: Arc<dyn RouteDialer<T>>,
    ) -> Result<(RouteKind, HostInstanceId, T), HostConnectError> {
        let ordered = self.order_routes(routes, last_working)?;
        let mut join_set = JoinSet::new();
        for route in ordered.into_iter().take(MAX_PARALLEL_ROUTE_RACES) {
            let dialer_c = Arc::clone(&dialer);
            join_set.spawn(async move {
                let res = dialer_c.dial_route(&route).await;
                (route, res)
            });
        }

        let mut last_err: Option<HostConnectError> = None;
        while let Some(joined) = join_set.join_next().await {
            let Ok((route, outcome)) = joined else {
                continue;
            };
            match outcome {
                Ok((ack_id, handle)) => {
                    if let Some(expected) = expected_host_id
                        && ack_id != expected
                    {
                        join_set.abort_all();
                        return Err(HostConnectError::HostIdentityMismatch);
                    }
                    join_set.abort_all();
                    return Ok((route, ack_id, handle));
                }
                Err(err) => {
                    let cerr = HostConnectError::from(err);
                    if matches!(
                        cerr,
                        HostConnectError::HostIdentityMismatch
                            | HostConnectError::AuthFailed
                            | HostConnectError::AuthExpired
                    ) {
                        join_set.abort_all();
                        return Err(cerr);
                    }
                    last_err = Some(cerr);
                }
            }
        }
        Err(last_err.unwrap_or(HostConnectError::Transport("all routes failed".into())))
    }
}
