//! How a remote computer's connection reads on every screen: words, color and mark.

use gpui::{AnyElement, ElementId, Hsla, IntoElement as _, Styled as _, div, px};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_workbench_store::RemoteHostOsKind;

use crate::loading::{SpinnerSize, render_spinner};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub const REMOTE_COMPUTER_ICON: AssetIcon = AssetIcon::Cpu;

pub const fn host_icon_for(host_id: &HostId) -> AssetIcon {
    match host_id {
        HostId::Local => AssetIcon::Laptop,
        HostId::Remote(_) => REMOTE_COMPUTER_ICON,
    }
}

#[derive(Clone, PartialEq)]
pub struct ComputerStatus {
    pub words: String,
    pub color: Hsla,
    pub is_connecting: bool,
    is_pausing: bool,
}

impl ComputerStatus {
    pub fn of(state: &HostConnectionState, palette: &SagePalette) -> Self {
        use HostConnectionState as S;
        let (words, color) = match state {
            S::Connected {
                active_route,
                rtt_ms,
            } => {
                let route = match active_route {
                    RouteKind::TailscaleServeWss { .. } => "Tailscale Serve",
                    RouteKind::TailscaleSsh { .. } => "Tailscale SSH",
                    RouteKind::DirectSsh { .. } => "SSH",
                };
                let speed = rtt_ms.map(|ms| format!(" · {ms} ms")).unwrap_or_default();
                return Self {
                    words: format!("Connected · {route}{speed}"),
                    color: palette.success,
                    is_connecting: false,
                    is_pausing: false,
                };
            }
            S::Connecting { .. } => ("Connecting…", palette.accent),
            S::Bootstrapping { stage } => (setup_words(*stage), palette.accent),
            S::Authenticating => ("Signing in…", palette.accent),
            S::Reconnecting { .. } => ("Reconnecting…", palette.accent),
            S::Failed { error } => match error {
                HostConnectError::AuthExpired => ("Sign-in expired", palette.warning),
                HostConnectError::SignInCancelled => ("Not signed in", palette.warning),
                HostConnectError::AuthFailed => ("Sign-in failed", palette.danger),
                HostConnectError::HostKeyChanged { .. } => ("SSH key changed", palette.danger),
                HostConnectError::HostIdentityMismatch => {
                    ("Another computer answered", palette.danger)
                }
                _ => ("Could not reach", palette.danger),
            },
            S::Disconnected => ("Offline", palette.text_dim),
        };
        Self {
            words: words.to_owned(),
            color,
            is_connecting: state.is_connecting(),
            is_pausing: state.is_in_long_pause(),
        }
    }

    pub fn of_host(state: &WorkbenchState, host_id: &HostId, palette: &SagePalette) -> Self {
        if host_id.is_local() {
            return Self {
                words: "This computer".to_owned(),
                color: palette.success,
                is_connecting: false,
                is_pausing: false,
            };
        }
        let connection = state.host_connection_state(host_id);
        Self::of(
            connection.unwrap_or(&HostConnectionState::Disconnected),
            palette,
        )
    }

    /// The status with the computer's name, which carries the words unless it is connected.
    pub fn named(
        state: &WorkbenchState,
        host_id: &HostId,
        palette: &SagePalette,
    ) -> (Self, String) {
        let status = Self::of_host(state, host_id, palette);
        let name = state.host_display_name(host_id);
        let label = if state.is_host_connected(host_id) {
            name
        } else {
            format!("{name} · {}", status.words)
        };
        (status, label)
    }

    pub fn of_first_connection(
        state: &WorkbenchState,
        palette: &SagePalette,
    ) -> Option<(Self, String)> {
        let (name, connection) = state.hosts.first_connection.as_ref()?;
        let status = Self::of(connection, palette);
        let label = format!("{name} · {}", status.words);
        Some((status, label))
    }

    pub fn mark(&self, id: impl Into<ElementId>) -> AnyElement {
        if self.is_connecting && !self.is_pausing {
            return render_spinner(id, SpinnerSize::Xs, self.color, true);
        }
        div()
            .size(px(6.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(self.color)
            .into_any_element()
    }
}

const fn setup_words(stage: BootstrapStage) -> &'static str {
    match stage {
        BootstrapStage::CheckingBinary => "Checking Sage there…",
        BootstrapStage::DownloadingBinary => "Downloading Sage…",
        BootstrapStage::UploadingBinary => "Copying Sage there…",
        BootstrapStage::StartingDaemon | BootstrapStage::WaitingForSocket => "Starting Sage there…",
    }
}

pub struct SavedComputer {
    pub host_id: Option<HostId>,
    pub saved_id: String,
    pub name: String,
    pub detail: String,
    pub status: ComputerStatus,
}

pub fn saved_computers(state: &WorkbenchState, palette: &SagePalette) -> Vec<SavedComputer> {
    let describe = |record: &sage_workbench_store::RemoteHostRecord| {
        let host_id = HostInstanceId::parse(&record.host_id)
            .ok()
            .map(HostId::Remote);
        let connection = state.runtime.host_connection_state(&record.host_id);
        let status = ComputerStatus::of(&connection, palette);
        let hint = match (&connection, host_id) {
            (HostConnectionState::Failed { .. }, _) => " · click to try again",
            (HostConnectionState::Disconnected, None) => " · click to connect",
            (HostConnectionState::Disconnected, Some(_)) => " · cached",
            _ => "",
        };
        let system = record.os_kind.map(system_name);
        let system = system.map(|name| format!("{name} · ")).unwrap_or_default();
        SavedComputer {
            host_id,
            saved_id: record.host_id.clone(),
            name: record.display_name.clone(),
            detail: format!("{system}{}{hint}", status.words),
            status,
        }
    };
    state.hosts.records.iter().map(describe).collect()
}

pub const fn system_name(system: RemoteHostOsKind) -> &'static str {
    match system {
        RemoteHostOsKind::MacOs => "macOS",
        RemoteHostOsKind::Windows => "Windows",
        RemoteHostOsKind::Linux => "Linux",
    }
}
