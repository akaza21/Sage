//! Async runtime host lifecycle, discovery, and daemon actions (`M2b`).

use gpui::Context;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_remote_transport::ssh_config::DiscoveredSshHost;
use sage_workbench_store::RemoteHostRecord;

use super::format::ssh_host_to_record;
use crate::settings::SettingsView;
use sage_gpui_core::runtime::{HostTestOutcome, friendly_connect_error, to_store_os};
use sage_gpui_core::ui::{system_name, toast};

impl SettingsView {
    pub(crate) fn reload_remote_hosts_snapshot(&mut self, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        if let Ok(hosts) = rt.list_remote_hosts() {
            self.remote_hosts.hosts = hosts;
        }
        if let Ok(prefs) = rt.remote_hosts_preferences() {
            self.remote_hosts.prefs = prefs;
        }
        self.remote_hosts.sharing = rt.sharing_preferences();
        self.remote_hosts.states = rt.host_connection_states();
        self.remote_hosts.loaded = true;
    }

    pub(crate) fn sync_remote_hosts_to_state(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.refresh_host_registry();
            cx.notify();
        });
    }

    pub(crate) fn refresh_remote_hosts_section(&mut self, cx: &mut Context<Self>) {
        self.reload_remote_hosts_snapshot(cx);
        if self.remote_hosts.prefs.auto_import_ssh_config {
            self.refresh_ssh_config_discovery(cx);
        } else {
            self.remote_hosts.ssh_discovered.clear();
            self.remote_hosts.ssh_error = None;
        }
        if self.remote_hosts.prefs.auto_discover_tailscale {
            self.refresh_tailscale_discovery(cx);
        } else {
            self.remote_hosts.tailscale = None;
            self.remote_hosts.tailscale_error = None;
        }
        cx.notify();
    }

    pub(crate) fn refresh_ssh_config_discovery(&mut self, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        match rt.discover_ssh_config_hosts() {
            Ok(list) => {
                self.remote_hosts.ssh_discovered = list;
                self.remote_hosts.ssh_error = None;
            }
            Err(err) => self.remote_hosts.ssh_error = Some(err.public_message()),
        }
        cx.notify();
    }

    pub(crate) fn refresh_tailscale_discovery(&mut self, cx: &mut Context<Self>) {
        if self.remote_hosts.tailscale_loading {
            return;
        }
        self.remote_hosts.tailscale_loading = true;
        self.remote_hosts.tailscale_error = None;
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.probe_tailscale_peers().await;
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.tailscale_loading = false;
                match res {
                    Ok(status) => {
                        view.remote_hosts.tailscale = Some(status);
                        view.remote_hosts.tailscale_error = None;
                    }
                    Err(err) => view.remote_hosts.tailscale_error = Some(err.public_message()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn save_remote_host_form(&mut self, cx: &mut Context<Self>) {
        let rec = match self.remote_hosts.build_record_from_form(cx) {
            Ok(r) => r,
            Err(err) => {
                self.remote_hosts.form.form_error = Some(err);
                cx.notify();
                return;
            }
        };
        let rt = self.state.read(cx).runtime.clone();
        match rt.upsert_remote_host(rec) {
            Ok(saved) => {
                let saved_id = saved.host_id.clone();
                let max_mode = saved.max_access_mode;
                cx.spawn(async move |_, _| {
                    let _ = rt
                        .sync_remote_host_max_access_mode(&saved_id, Some(max_mode))
                        .await;
                })
                .detach();
                self.remote_hosts.form_open = false;
                self.remote_hosts.form.form_error = None;
                let words = format!("Saved {}", saved.display_name);
                toast(&self.state, words, false, cx);
                self.reload_remote_hosts_snapshot(cx);
                self.sync_remote_hosts_to_state(cx);
            }
            Err(err) => self.remote_hosts.form.form_error = Some(err.to_string()),
        }
        cx.notify();
    }

    pub(crate) fn test_remote_host_form(&mut self, cx: &mut Context<Self>) {
        let rec = match self.remote_hosts.build_record_from_form(cx) {
            Ok(r) => r,
            Err(err) => {
                self.remote_hosts.form.form_error = Some(err);
                cx.notify();
                return;
            }
        };
        self.remote_hosts.form.form_error = None;
        self.remote_hosts.form.testing = true;
        self.remote_hosts.form.test_result = None;
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.test_remote_host(rec).await;
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.form.testing = false;
                view.remote_hosts.form.test_result = Some(
                    res.map(test_answer)
                        .map_err(|e| format!("Could not connect: {}", e.public_message())),
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn import_ssh_host(&mut self, ssh: DiscoveredSshHost, cx: &mut Context<Self>) {
        let rec = ssh_host_to_record(&ssh, &self.remote_hosts.prefs);
        let rt = self.state.read(cx).runtime.clone();
        match rt.upsert_remote_host(rec) {
            Ok(saved) => {
                let words = format!("Imported {}", saved.display_name);
                toast(&self.state, words, false, cx);
                self.reload_remote_hosts_snapshot(cx);
                self.sync_remote_hosts_to_state(cx);
            }
            Err(err) => toast(
                &self.state,
                format!("Could not import the host: {err}"),
                true,
                cx,
            ),
        }
        cx.notify();
    }

    pub(crate) fn connect_or_disconnect_host(
        &mut self,
        host_id: String,
        connect: bool,
        cx: &mut Context<Self>,
    ) {
        self.remote_hosts.tested = None;
        let rt = self.state.read(cx).runtime.clone();
        if !connect {
            let _ = rt.disconnect_remote_host(&host_id);
            self.remote_hosts.status_panel = None;
            self.reload_remote_hosts_snapshot(cx);
            self.sync_remote_hosts_to_state(cx);
            cx.notify();
            return;
        }
        if !self.remote_hosts.busy_host_ids.insert(host_id.clone()) {
            return;
        }
        let display_name = self.remote_hosts.name_of(&host_id);
        rt.mark_host_connecting(&host_id);
        self.reload_remote_hosts_snapshot(cx);
        self.sync_remote_hosts_to_state(cx);
        cx.spawn(async move |this, cx| {
            let res = rt.connect_remote_host(&host_id, true, true).await;
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.busy_host_ids.remove(&host_id);
                match res {
                    Ok(Some(rec)) => {
                        if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                            view.state
                                .update(cx, |s, cx| s.spawn_remote_resync(iid, cx));
                        }
                    }
                    Ok(None) | Err(HostConnectError::SignInCancelled) => {}
                    Err(err) => {
                        let state = rt.host_connection_state(&host_id);
                        if !matches!(state, HostConnectionState::Failed { .. }) {
                            let words = friendly_connect_error(&display_name, &err.to_string());
                            toast(&view.state, words, true, cx);
                        }
                    }
                }
                view.reload_remote_hosts_snapshot(cx);
                view.sync_remote_hosts_to_state(cx);
                view.state
                    .update(cx, |s, cx| s.connect_later(&host_id, 0, cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn test_saved_host(&mut self, rec: RemoteHostRecord, cx: &mut Context<Self>) {
        let host_id = rec.host_id.clone();
        let display_name = rec.display_name.clone();
        if !self.remote_hosts.busy_host_ids.insert(host_id.clone()) {
            return;
        }
        self.remote_hosts.tested = None;
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.test_remote_host(rec).await;
            if res.is_ok() {
                rt.clear_failed_host_state(&host_id);
            }
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.busy_host_ids.remove(&host_id);
                let ok = res.is_ok();
                view.remote_hosts.tested = match res {
                    Err(e)
                        if e.public_message() == HostConnectError::SignInCancelled.to_string() =>
                    {
                        None
                    }
                    res => {
                        let refused = |e: sage_core::error::AppError| {
                            friendly_connect_error(&display_name, &e.public_message())
                        };
                        Some((host_id, res.map(test_answer).map_err(refused)))
                    }
                };
                view.reload_remote_hosts_snapshot(cx);
                if ok {
                    view.sync_remote_hosts_to_state(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn remove_saved_host(&mut self, host_id: String, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        match rt.delete_remote_host(&host_id) {
            Ok(()) => {
                self.remote_hosts.confirm_remove_id = None;
                self.remote_hosts.status_panel = None;
                let words = format!("Removed {}", self.remote_hosts.name_of(&host_id));
                toast(&self.state, words, false, cx);
                self.reload_remote_hosts_snapshot(cx);
                self.state.update(cx, |s, cx| {
                    s.remove_deleted_host_state(&host_id, cx);
                    cx.notify();
                });
            }
            Err(err) => toast(
                &self.state,
                format!("Could not remove the host: {err}"),
                true,
                cx,
            ),
        }
        cx.notify();
    }
}

fn test_answer(out: HostTestOutcome) -> String {
    let system = system_name(to_store_os(out.os));
    format!(
        "Connection OK: {} · {system} · answers in {} ms",
        out.host_name, out.rtt_ms
    )
}
