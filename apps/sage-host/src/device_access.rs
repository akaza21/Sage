//! Single-use tickets that open a paired device's connection, and the check that ends it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use uuid::Uuid;

use crate::daemon_queue::DaemonState;
use crate::pair::paired_devices;

const MAX_WS_TICKETS: usize = 64;
pub(crate) const WS_TICKET_TTL: Duration = Duration::from_secs(30);
const PAIRING_CHECK_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct TicketStore(HashMap<String, Ticket>);

struct Ticket {
    expires_at: Instant,
    device: String,
}

impl TicketStore {
    pub(crate) fn mint(&mut self, device: String) -> String {
        let now = Instant::now();
        self.0.retain(|_, ticket| ticket.expires_at > now);
        while self.0.len() >= MAX_WS_TICKETS {
            let Some(oldest) = self.0.keys().next().cloned() else {
                break;
            };
            self.0.remove(&oldest);
        }
        let ticket = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let expires_at = now + WS_TICKET_TTL;
        self.0.insert(ticket.clone(), Ticket { expires_at, device });
        ticket
    }

    pub(crate) fn device_for(&mut self, ticket: &str) -> Option<String> {
        let now = Instant::now();
        self.0.retain(|_, ticket| ticket.expires_at > now);
        self.0.get(ticket).map(|entry| entry.device.clone())
    }

    pub(crate) fn redeem(&mut self, ticket: &str) -> Option<String> {
        let ticket = self.0.remove(ticket)?;
        (ticket.expires_at > Instant::now()).then_some(ticket.device)
    }
}

/// Waits until `device`, the hash of its token, may no longer stay connected: it is not paired any
/// more, or this computer left the address it came through.
pub(crate) async fn until_cut_off(
    state: &DaemonState,
    device: &str,
    mut withdrawn: watch::Receiver<()>,
) {
    tokio::select! {
        () = until_forgotten(state, device) => {}
        _ = withdrawn.changed() => {}
    }
}

async fn until_forgotten(state: &DaemonState, device: &str) {
    let mut changes = state.pairings_changed.subscribe();
    loop {
        let paired = paired_devices(state.engine.profile_dir());
        if paired.is_ok_and(|paired| paired.iter().all(|entry| entry.token_sha256 != device)) {
            return;
        }
        let _ = tokio::time::timeout(PAIRING_CHECK_INTERVAL, changes.changed()).await;
    }
}

/// Ends the terminals that a device opened before its pairing was removed.
pub(crate) fn end_terminals_of_forgotten(state: &DaemonState) {
    let devices = state.engine.devices_with_terminals();
    if devices.is_empty() {
        return;
    }
    let Ok(paired) = paired_devices(state.engine.profile_dir()) else {
        return;
    };
    for device in devices {
        if paired.iter().all(|entry| entry.token_sha256 != device) {
            state.engine.close_terminals_of_device(&device);
        }
    }
}

/// Binds a Tailscale HTTP `/sage/v1/attachments` upload to the authenticated device's WS
/// `client_id` (or device-scoped fallback when no WS session is open yet), rejecting
/// cross-device `X-Sage-Client-Id` spoofing with `403` (`#1416`).
pub(crate) fn resolve_attachment_owner(
    state: &DaemonState,
    device: &str,
    requested_client_id: Option<String>,
) -> Result<String, (u16, &'static str)> {
    let clients = state
        .clients
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(raw_cid) = requested_client_id {
        let cid = raw_cid.trim();
        let valid =
            !cid.is_empty() && cid.len() <= 128 && cid.bytes().all(|b| b.is_ascii_graphic());
        if !valid {
            return Err((400, "invalid X-Sage-Client-Id"));
        }
        if clients
            .get(cid)
            .is_some_and(|h| h.device.as_deref() != Some(device))
        {
            return Err((403, "client id does not match authenticated device"));
        }
        return Ok(cid.to_owned());
    }
    let mut matching = clients
        .iter()
        .filter(|(_, h)| h.device.as_deref() == Some(device))
        .map(|(cid, _)| cid.clone());
    match (matching.next(), matching.next()) {
        (Some(single), None) => Ok(single),
        (Some(_), Some(_)) => Err((400, "X-Sage-Client-Id required for multiple sessions")),
        (None, _) => Ok(format!("tailscale-device:{device}")),
    }
}
