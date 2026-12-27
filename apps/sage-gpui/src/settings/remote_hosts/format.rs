//! Pure formatting, matching, and conversion helpers for `Settings -> Remote Hosts` (`M2b`).

use gpui::Hsla;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_remote_transport::ssh_config::DiscoveredSshHost;
use sage_remote_transport::tailscale_discovery::TailscalePeer;
use sage_workbench_store::{
    RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget, RemoteHostsPreferences,
};
use uuid::Uuid;

use crate::theme::SagePalette;

pub(crate) const ACCESS_MODE_CHOICES: &[(SessionAccessMode, &str)] = &[
    (SessionAccessMode::ReadOnly, "Read-only"),
    (SessionAccessMode::Ask, "Supervised"),
    (SessionAccessMode::WorkspaceWrite, "Workspace"),
    (SessionAccessMode::Auto, "Auto"),
];

pub(crate) fn first_ssh_target(rec: &RemoteHostRecord) -> Option<RemoteHostSshTarget> {
    rec.routes.iter().find_map(|r| match r {
        RemoteHostRoute::DirectSsh { target } | RemoteHostRoute::TailscaleSsh { target } => {
            Some(target.clone())
        }
        RemoteHostRoute::TailscaleServeWss { .. } => None,
    })
}

pub(crate) fn ssh_host_to_record(
    ssh: &DiscoveredSshHost,
    prefs: &RemoteHostsPreferences,
) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: format!("pending:{}", Uuid::new_v4().simple()),
        display_name: ssh.alias.clone(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: ssh.target.user.clone(),
                host: ssh.alias.clone(),
                port: ssh.target.port,
                identity_file: ssh.target.identity_file.clone(),
                proxy_jump: ssh.target.proxy_jump.clone(),
            },
        }],
        preferred_route_kind: Some("directSsh".to_owned()),
        os_kind: None,
        arch: None,
        tailnet_name: None,
        always_on: false,
        auto_connect: false,
        idle_shutdown_policy: prefs.default_idle_policy,
        max_access_mode: SessionAccessMode::Auto,
        connect_timeout_secs: prefs.default_connect_timeout_secs,
        last_seen_ms: None,
        cached_summary: None,
    }
}

pub(crate) fn ssh_host_already_added(hosts: &[RemoteHostRecord], ssh: &DiscoveredSshHost) -> bool {
    hosts.iter().any(|rec| {
        rec.routes.iter().any(|r| match r {
            RemoteHostRoute::DirectSsh { target } | RemoteHostRoute::TailscaleSsh { target } => {
                target.host == ssh.alias || target.host == ssh.target.host
            }
            RemoteHostRoute::TailscaleServeWss { .. } => false,
        })
    })
}

pub(crate) fn peer_already_added(hosts: &[RemoteHostRecord], peer: &TailscalePeer) -> bool {
    let dns = peer.dns_name.trim_end_matches('.');
    hosts.iter().any(|rec| {
        rec.display_name == peer.host_name
            || rec.routes.iter().any(|r| match r {
                RemoteHostRoute::TailscaleServeWss { url } => !dns.is_empty() && url.contains(dns),
                RemoteHostRoute::TailscaleSsh { target }
                | RemoteHostRoute::DirectSsh { target } => {
                    target.host == peer.host_name
                        || (!dns.is_empty() && target.host == dns)
                        || peer.tailscale_ips.iter().any(|ip| ip == &target.host)
                }
            })
    })
}

pub(crate) fn short_fingerprint_label(rec: &RemoteHostRecord) -> Option<String> {
    HostInstanceId::parse(&rec.host_id)
        .ok()
        .map(|id| id.short_fingerprint())
}

pub(crate) fn os_arch_label(rec: &RemoteHostRecord) -> Option<String> {
    match (rec.os_kind, rec.arch) {
        (Some(os), Some(arch)) => Some(format!("{} · {}", os.as_str(), arch.as_str())),
        (Some(os), None) => Some(os.as_str().to_owned()),
        (None, Some(arch)) => Some(arch.as_str().to_owned()),
        (None, None) => None,
    }
}

pub(crate) fn route_priority_and_target(
    idx: usize,
    r: &RemoteHostRoute,
) -> (String, &'static str, String) {
    let prio = format!("#{}", idx + 1);
    match r {
        RemoteHostRoute::TailscaleServeWss { url } => (prio, "Tailscale Serve", url.clone()),
        RemoteHostRoute::TailscaleSsh { target } => {
            (prio, "Tailscale SSH", format_ssh_target(target))
        }
        RemoteHostRoute::DirectSsh { target } => (prio, "Direct SSH", format_ssh_target(target)),
    }
}

fn format_ssh_target(t: &RemoteHostSshTarget) -> String {
    let u = t
        .user
        .as_deref()
        .map(|u| format!("{u}@"))
        .unwrap_or_default();
    let p = t.port.map(|p| format!(":{p}")).unwrap_or_default();
    format!("{u}{}{p}", t.host)
}

pub(crate) fn is_auth_expired(state: &HostConnectionState) -> bool {
    matches!(
        state,
        HostConnectionState::Failed {
            error: HostConnectError::AuthExpired
        }
    )
}

pub(crate) fn connection_state_pill(
    state: &HostConnectionState,
    p: SagePalette,
) -> (String, Hsla, Hsla) {
    let ok_bg = p.success.opacity(0.14);
    let warn_bg = p.warning.opacity(0.14);
    match state {
        HostConnectionState::Connected {
            active_route,
            rtt_ms,
        } => {
            let rtt = rtt_ms.map(|m| format!(" · {m} ms")).unwrap_or_default();
            let route = match active_route {
                RouteKind::TailscaleServeWss { .. } => "Tailscale Serve",
                RouteKind::TailscaleSsh { .. } => "Tailscale SSH",
                RouteKind::DirectSsh { .. } => "SSH",
            };
            (format!("Connected · {route}{rtt}"), ok_bg, p.success)
        }
        HostConnectionState::Connecting { .. } => {
            ("Connecting…".into(), p.accent_surface, p.accent_text)
        }
        HostConnectionState::Bootstrapping { stage } => {
            let s = match stage {
                BootstrapStage::CheckingBinary => "checking binary",
                BootstrapStage::DownloadingBinary => "downloading binary",
                BootstrapStage::UploadingBinary => "uploading binary",
                BootstrapStage::StartingDaemon => "starting daemon",
                BootstrapStage::WaitingForSocket => "waiting for socket",
            };
            (
                format!("Bootstrapping · {s}"),
                p.accent_surface,
                p.accent_text,
            )
        }
        HostConnectionState::Authenticating => {
            ("Authenticating".into(), p.accent_surface, p.accent_text)
        }
        HostConnectionState::Reconnecting { next_retry_ms, .. } => (
            format!("Reconnecting ({}s)", (next_retry_ms / 1000).max(1)),
            warn_bg,
            p.warning,
        ),
        HostConnectionState::Failed {
            error: HostConnectError::AuthExpired,
        } => ("Sign-in expired".into(), warn_bg, p.warning),
        HostConnectionState::Failed { error } => {
            let msg = match error {
                HostConnectError::AuthFailed => "Sign-in failed",
                HostConnectError::HostIdentityMismatch => "Host key changed",
                _ => "Could not reach",
            };
            (msg.into(), p.danger_surface, p.danger)
        }
        HostConnectionState::Disconnected => ("Disconnected".into(), p.fill_soft, p.text_secondary),
    }
}
