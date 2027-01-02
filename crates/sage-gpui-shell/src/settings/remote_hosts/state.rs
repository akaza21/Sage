//! UI state for `Settings -> Remote Hosts` (`M2b`).

use std::collections::{HashMap, HashSet};

use gpui::{App, AppContext as _, Context, Entity, Window};
use gpui_component::input::InputState;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_host::pair::PendingPairingCode;
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::HostStatusResponse;
use sage_remote_transport::ssh_config::DiscoveredSshHost;
use sage_remote_transport::tailscale_discovery::{TailscalePeer, TailscaleStatus};
use sage_workbench_store::{
    RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget, RemoteHostsPreferences,
    SharingPreferences,
};
use uuid::Uuid;

use super::format::first_ssh_target;

#[derive(Clone)]
pub(crate) struct HostFormState {
    pub(crate) editing_host_id: Option<String>,
    pub(crate) use_tailscale_ssh: bool,
    pub(crate) display_name: Entity<InputState>,
    pub(crate) ssh_host: Entity<InputState>,
    pub(crate) ssh_user: Entity<InputState>,
    pub(crate) ssh_port: Entity<InputState>,
    pub(crate) identity_file: Entity<InputState>,
    pub(crate) proxy_jump: Entity<InputState>,
    pub(crate) connect_timeout_secs: u16,
    pub(crate) max_access_mode: SessionAccessMode,
    pub(crate) auto_connect: bool,
    pub(crate) testing: bool,
    pub(crate) test_result: Option<Result<String, String>>,
    pub(crate) form_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct PairingModalState {
    pub(crate) peer_name: String,
    pub(crate) wss_url: Entity<InputState>,
    pub(crate) pairing_code: Entity<InputState>,
    pub(crate) label: Entity<InputState>,
    pub(crate) submitting: bool,
    pub(crate) error: Option<String>,
}

pub(crate) struct RemoteHostsSettingsState {
    pub(crate) hosts: Vec<RemoteHostRecord>,
    pub(crate) prefs: RemoteHostsPreferences,
    pub(crate) sharing: SharingPreferences,
    pub(crate) states: HashMap<String, HostConnectionState>,
    pub(crate) ssh_discovered: Vec<DiscoveredSshHost>,
    pub(crate) ssh_error: Option<String>,
    pub(crate) tailscale: Option<TailscaleStatus>,
    pub(crate) tailscale_error: Option<String>,
    pub(crate) tailscale_loading: bool,
    pub(crate) loaded: bool,
    pub(crate) busy_host_ids: HashSet<String>,
    pub(crate) confirm_remove_id: Option<String>,
    pub(crate) confirm_stop: Option<(String, String)>,
    pub(crate) status_panel: Option<(String, HostStatusResponse)>,
    pub(crate) tested: Option<(String, Result<String, String>)>,
    pub(crate) pairing_code: Option<PendingPairingCode>,
    pub(crate) forgetting_device: Option<String>,
    pub(crate) form_open: bool,
    pub(crate) form: HostFormState,
    pub(crate) pair_open: bool,
    pub(crate) pair_form: PairingModalState,
    pub(crate) prefs_open: bool,
    pub(crate) sharing_open: bool,
}

impl RemoteHostsSettingsState {
    pub(crate) fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let mk = |ph: &'static str, window: &mut Window, cx: &mut Context<V>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        Self {
            hosts: Vec::new(),
            prefs: RemoteHostsPreferences::default(),
            sharing: SharingPreferences::default(),
            states: HashMap::new(),
            ssh_discovered: Vec::new(),
            ssh_error: None,
            tailscale: None,
            tailscale_error: None,
            tailscale_loading: false,
            loaded: false,
            busy_host_ids: HashSet::new(),
            confirm_remove_id: None,
            confirm_stop: None,
            status_panel: None,
            tested: None,
            pairing_code: None,
            forgetting_device: None,
            form_open: false,
            form: HostFormState {
                editing_host_id: None,
                use_tailscale_ssh: false,
                display_name: mk("e.g. Build Box", window, cx),
                ssh_host: mk("hostname or ~/.ssh/config alias", window, cx),
                ssh_user: mk("optional SSH user", window, cx),
                ssh_port: mk("22", window, cx),
                identity_file: mk("~/.ssh/id_ed25519 (optional)", window, cx),
                proxy_jump: mk("bastion host (optional)", window, cx),
                connect_timeout_secs: 15,
                max_access_mode: SessionAccessMode::Auto,
                auto_connect: false,
                testing: false,
                test_result: None,
                form_error: None,
            },
            pair_open: false,
            pair_form: PairingModalState {
                peer_name: String::new(),
                wss_url: mk("wss://host.tailnet.ts.net/ws", window, cx),
                pairing_code: mk("6-12 character pairing code", window, cx),
                label: mk("Sage Desktop", window, cx),
                submitting: false,
                error: None,
            },
            prefs_open: false,
            sharing_open: false,
        }
    }

    pub(crate) fn name_of(&self, host_id: &str) -> String {
        let saved = self.hosts.iter().find(|host| host.host_id == host_id);
        saved.map_or_else(|| host_id.to_owned(), |host| host.display_name.clone())
    }

    pub(crate) fn open_add_form(&mut self, window: &mut Window, cx: &mut App) {
        self.form.editing_host_id = None;
        self.form.use_tailscale_ssh = false;
        self.form.connect_timeout_secs = self.prefs.default_connect_timeout_secs;
        self.form.max_access_mode = SessionAccessMode::Auto;
        self.form.auto_connect = false;
        self.form.testing = false;
        self.form.test_result = None;
        self.form.form_error = None;
        for ent in [
            &self.form.display_name,
            &self.form.ssh_host,
            &self.form.ssh_user,
            &self.form.ssh_port,
            &self.form.identity_file,
            &self.form.proxy_jump,
        ] {
            ent.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.form_open = true;
        self.pair_open = false;
    }

    pub(crate) fn open_edit_form(
        &mut self,
        rec: &RemoteHostRecord,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.tested = None;
        let ssh = first_ssh_target(rec);
        self.form.editing_host_id = Some(rec.host_id.clone());
        self.form.use_tailscale_ssh = matches!(
            rec.routes.first(),
            Some(RemoteHostRoute::TailscaleSsh { .. })
        );
        self.form.connect_timeout_secs = rec.connect_timeout_secs;
        self.form.max_access_mode = rec.max_access_mode;
        self.form.auto_connect = rec.auto_connect;
        self.form.testing = false;
        self.form.test_result = None;
        self.form.form_error = None;
        let port = ssh
            .as_ref()
            .and_then(|t| t.port)
            .map(|p| p.to_string())
            .unwrap_or_default();
        for (ent, val) in [
            (&self.form.display_name, rec.display_name.as_str()),
            (
                &self.form.ssh_host,
                ssh.as_ref().map_or("", |t| t.host.as_str()),
            ),
            (
                &self.form.ssh_user,
                ssh.as_ref().and_then(|t| t.user.as_deref()).unwrap_or(""),
            ),
            (&self.form.ssh_port, port.as_str()),
            (
                &self.form.identity_file,
                ssh.as_ref()
                    .and_then(|t| t.identity_file.as_deref())
                    .unwrap_or(""),
            ),
            (
                &self.form.proxy_jump,
                ssh.as_ref()
                    .and_then(|t| t.proxy_jump.as_deref())
                    .unwrap_or(""),
            ),
        ] {
            ent.update(cx, |s, cx| s.set_value(val, window, cx));
        }
        self.form_open = true;
        self.pair_open = false;
    }

    pub(crate) fn open_tailscale_ssh_form(
        &mut self,
        peer: &TailscalePeer,
        window: &mut Window,
        cx: &mut App,
    ) {
        let target_host = (!peer.dns_name.is_empty())
            .then_some(peer.dns_name.trim_end_matches('.'))
            .or_else(|| peer.tailscale_ips.first().map(String::as_str))
            .unwrap_or(peer.host_name.as_str());
        self.open_add_form(window, cx);
        self.form.use_tailscale_ssh = true;
        self.form
            .display_name
            .update(cx, |s, cx| s.set_value(peer.host_name.clone(), window, cx));
        self.form
            .ssh_host
            .update(cx, |s, cx| s.set_value(target_host.to_owned(), window, cx));
    }

    pub(crate) fn open_pairing_modal(
        &mut self,
        peer_name: String,
        default_wss: String,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.pair_form.peer_name = peer_name;
        self.pair_form.submitting = false;
        self.pair_form.error = None;
        self.pair_form
            .wss_url
            .update(cx, |s, cx| s.set_value(default_wss, window, cx));
        self.pair_form
            .pairing_code
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.pair_form
            .label
            .update(cx, |s, cx| s.set_value("Sage Desktop", window, cx));
        self.pair_open = true;
        self.form_open = false;
    }

    pub(crate) fn build_record_from_form(&self, cx: &App) -> Result<RemoteHostRecord, String> {
        let read = |e: &Entity<InputState>| e.read(cx).value().trim().to_owned();
        let opt = |e: &Entity<InputState>| {
            let v = read(e);
            (!v.is_empty()).then_some(v)
        };
        let existing = self
            .form
            .editing_host_id
            .as_deref()
            .and_then(|id| self.hosts.iter().find(|r| r.host_id == id));
        let mut routes = existing.map_or_else(Vec::new, |prev| prev.routes.clone());
        let is_ssh =
            |route: &RemoteHostRoute| !matches!(route, RemoteHostRoute::TailscaleServeWss { .. });
        let ssh_at = routes.iter().position(is_ssh);
        if let Some(at) = ssh_at {
            routes.remove(at);
        }
        let host = read(&self.form.ssh_host);
        if host.is_empty() && routes.is_empty() {
            return Err("SSH host or alias is required.".to_owned());
        }
        let port = match opt(&self.form.ssh_port) {
            Some(raw) => Some(
                raw.parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0)
                    .ok_or_else(|| "SSH port must be between 1 and 65535.".to_owned())?,
            ),
            None => None,
        };
        let display_name = opt(&self.form.display_name)
            .or_else(|| (!host.is_empty()).then(|| host.clone()))
            .or_else(|| existing.map(|r| r.display_name.clone()))
            .ok_or_else(|| "Display name is required.".to_owned())?;
        if !host.is_empty() {
            let target = RemoteHostSshTarget {
                user: opt(&self.form.ssh_user),
                host,
                port,
                identity_file: opt(&self.form.identity_file),
                proxy_jump: opt(&self.form.proxy_jump),
            };
            let route = if self.form.use_tailscale_ssh {
                RemoteHostRoute::TailscaleSsh { target }
            } else {
                RemoteHostRoute::DirectSsh { target }
            };
            routes.insert(ssh_at.unwrap_or(routes.len()), route);
        }
        let host_id = existing
            .map(|r| r.host_id.clone())
            .unwrap_or_else(|| format!("pending:{}", Uuid::new_v4().simple()));
        Ok(RemoteHostRecord {
            host_id,
            display_name,
            routes,
            preferred_route_kind: existing.and_then(|r| r.preferred_route_kind.clone()),
            os_kind: existing.and_then(|r| r.os_kind),
            arch: existing.and_then(|r| r.arch),
            tailnet_name: existing.and_then(|r| r.tailnet_name.clone()),
            always_on: existing.is_some_and(|r| r.always_on),
            auto_connect: self.form.auto_connect,
            idle_shutdown_policy: existing
                .map(|r| r.idle_shutdown_policy)
                .unwrap_or(self.prefs.default_idle_policy),
            max_access_mode: self.form.max_access_mode,
            connect_timeout_secs: self.form.connect_timeout_secs,
            last_seen_ms: existing.and_then(|r| r.last_seen_ms),
            cached_summary: existing.and_then(|r| r.cached_summary.clone()),
        })
    }
}
