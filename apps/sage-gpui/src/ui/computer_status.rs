//! How a remote computer's connection reads on every screen: words, color and mark.

use gpui::{
    AnyElement, Div, ElementId, Hsla, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_workbench_store::RemoteHostOsKind;

use super::{tinted_icon, words};
use crate::loading::{SpinnerSize, render_spinner};
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};

pub const REMOTE_COMPUTER_ICON: AssetIcon = AssetIcon::Cpu;

pub const fn host_icon_for(host_id: &HostId) -> AssetIcon {
    match host_id {
        HostId::Local => AssetIcon::Laptop,
        HostId::Remote(_) => REMOTE_COMPUTER_ICON,
    }
}

pub fn host_chip(
    host_id: HostId,
    host_name: SharedString,
    icon_px: f32,
    font_px: f32,
    max_name_px: Option<f32>,
    palette: SagePalette,
) -> Div {
    let label = div().min_w_0().truncate().child(host_name);
    h_flex()
        .flex_shrink_0()
        .min_w_0()
        .gap(px(if icon_px >= 13.0 { 6.0 } else { 4.0 }))
        .items_center()
        .text_size(ui_px(font_px))
        .text_color(palette.text_muted)
        .child(
            Icon::new(host_icon_for(&host_id))
                .size(px(icon_px))
                .flex_shrink_0(),
        )
        .child(match max_name_px {
            Some(max) => label.max_w(px(max)),
            None => label,
        })
}

#[derive(Clone, PartialEq)]
pub struct ComputerStatus {
    pub words: String,
    pub color: Hsla,
    pub is_connecting: bool,
    pub is_connected: bool,
    pub has_warning: bool,
    still_icon: Option<AssetIcon>,
}

impl ComputerStatus {
    pub fn of(state: &HostConnectionState, palette: &SagePalette) -> Self {
        use HostConnectionState as S;
        let (words, color, icon) = match state {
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
                return Self::connected(format!("Connected · {route}{speed}"), palette);
            }
            S::Connecting { .. } => ("Connecting…", palette.accent, None),
            S::Bootstrapping { stage } => (setup_words(*stage), palette.accent, None),
            S::Authenticating => ("Signing in…", palette.accent, None),
            S::Failed {
                error: HostConnectError::HelperInTheWay(reason),
            }
            | S::Reconnecting {
                last_error: HostConnectError::HelperInTheWay(reason),
                ..
            } => (
                words_in_the_way(*reason),
                palette.warning,
                Some(AssetIcon::TriangleAlert),
            ),
            S::Reconnecting { .. } => {
                let icon = state.is_in_long_pause().then_some(AssetIcon::Clock3);
                ("Reconnecting…", palette.accent, icon)
            }
            S::Failed { error } => {
                let (words, needs_you) = match error {
                    HostConnectError::AuthExpired => ("Sign-in expired", true),
                    HostConnectError::SignInCancelled => ("Not signed in", true),
                    refused if refused.is_refused_sign_in() => ("Sign-in failed", false),
                    HostConnectError::HostKeyChanged { .. } => ("SSH key changed", false),
                    HostConnectError::HostIdentityMismatch => ("Another host answered", false),
                    _ => ("Could not reach", false),
                };
                if needs_you {
                    (words, palette.warning, Some(AssetIcon::TriangleAlert))
                } else {
                    (words, palette.danger, Some(AssetIcon::CircleAlert))
                }
            }
            S::Disconnected => ("Offline", palette.text_dim, Some(AssetIcon::WifiOff)),
        };
        Self {
            words: words.to_owned(),
            color,
            is_connecting: state.is_connecting(),
            is_connected: false,
            has_warning: false,
            still_icon: icon,
        }
    }

    fn connected(words: String, palette: &SagePalette) -> Self {
        Self {
            words,
            color: palette.success,
            is_connecting: false,
            is_connected: true,
            has_warning: false,
            still_icon: Some(AssetIcon::CircleCheck),
        }
    }

    pub fn of_host(state: &WorkbenchState, host_id: &HostId, palette: &SagePalette) -> Self {
        if host_id.is_local() {
            return Self::connected("This device".to_owned(), palette);
        }
        let connection = state.host_connection_state(host_id);
        Self::of(
            connection.unwrap_or(&HostConnectionState::Disconnected),
            palette,
        )
        .warning_of_load(state, *host_id, palette)
    }

    pub fn warning_of_load(
        mut self,
        state: &WorkbenchState,
        host_id: HostId,
        palette: &SagePalette,
    ) -> Self {
        if let HostId::Remote(iid) = host_id
            && self.is_connected
            && let Some(warning) = state.hosts.load_warnings.get(&iid)
        {
            self.words = (*warning).to_owned();
            self.color = palette.warning;
            self.still_icon = Some(AssetIcon::TriangleAlert);
            self.has_warning = true;
        }
        self
    }

    fn needs_words(&self) -> bool {
        !self.is_connected || self.has_warning
    }

    /// The status with the computer's name, which carries the words unless it is connected.
    pub fn named(
        state: &WorkbenchState,
        host_id: &HostId,
        palette: &SagePalette,
    ) -> (Self, String) {
        let status = Self::of_host(state, host_id, palette);
        let name = state.host_display_name(host_id);
        let label = if status.needs_words() {
            format!("{name} · {}", status.words)
        } else {
            name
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
        match self.still_icon {
            Some(icon) => tinted_icon(icon, 12.0, self.color)
                .flex_shrink_0()
                .into_any_element(),
            None => render_spinner(id, SpinnerSize::Xs, self.color, true),
        }
    }

    /// The mark beside a computer's name, with the words unless it is connected.
    pub fn mark_with_words(
        &self,
        id: impl Into<ElementId>,
        size: f32,
        palette: &SagePalette,
    ) -> Div {
        h_flex()
            .flex_shrink_0()
            .gap(px(4.0))
            .child(self.mark(id))
            .when(self.needs_words(), |row| {
                let words = words(size, palette.text_secondary, self.words.clone());
                row.child(words.min_w_0().truncate())
            })
    }
}

const fn words_in_the_way(reason: HelperInTheWay) -> &'static str {
    match reason {
        HelperInTheWay::AppOpen => "Share or close Sage there to connect",
        HelperInTheWay::InUse => "Sage is in use there",
        HelperInTheWay::OldInUse => "An older Sage is in use there",
        HelperInTheWay::OldNotOurs => "An older Sage runs there",
        HelperInTheWay::Newer => "A newer Sage runs there",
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
        let status = match host_id {
            Some(host_id) => status.warning_of_load(state, host_id, palette),
            None => status,
        };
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
