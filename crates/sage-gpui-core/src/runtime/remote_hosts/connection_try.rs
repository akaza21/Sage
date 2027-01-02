//! Shared remote host connection deduplication key and outcome (`#1413`).

use std::path::Path;

use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::RouteKind;
use sage_remote_transport::bootstrap::sha256_hex;
use sage_remote_transport::host_manager::ConnectDedupeKey;
use sage_remote_transport::tailscale_transport::{CredentialStore, cred_store_dir};
use sage_workbench_store::RemoteHostRecord;

#[derive(Clone)]
pub(crate) struct ConnectedRemoteHost {
    pub(crate) record: RemoteHostRecord,
}

/// Builds a strict deduplication key that never shares connection attempts across differing
/// host identity, route policy, access policy, or paired credential state (`#1413`).
pub(crate) fn build_connect_dedupe_key(
    profile_dir: &Path,
    rec: &RemoteHostRecord,
    routes: &[RouteKind],
) -> ConnectDedupeKey {
    let expected_id = HostInstanceId::parse(&rec.host_id).ok();
    let cred_meta = expected_id
        .and_then(|id| {
            CredentialStore::in_dir(cred_store_dir(profile_dir))
                .load(id)
                .ok()
                .flatten()
        })
        .map_or_else(
            || "none".to_owned(),
            |cred| {
                format!(
                    "cred:{}:{}:{}",
                    cred.wss_url,
                    cred.tailnet_name.as_deref().unwrap_or(""),
                    sha256_hex(cred.token.as_bytes()),
                )
            },
        );
    let hint = format!(
        "tailnet={}|idle={:?}|max={:?}|{cred_meta}",
        rec.tailnet_name.as_deref().unwrap_or(""),
        rec.idle_shutdown_policy,
        rec.max_access_mode,
    );
    ConnectDedupeKey::for_host(&rec.host_id, routes, &hint)
}
