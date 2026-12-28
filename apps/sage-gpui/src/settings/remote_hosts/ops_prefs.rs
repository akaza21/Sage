//! Preferences, per-host policy updates, daemon control, and Tailscale pairing actions (`M2b`).

use gpui::{Context, Window};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostRecord, RemoteHostRoute, RemoteHostsPreferences,
};

use crate::settings::SettingsView;
use crate::ui::toast;

impl SettingsView {
    pub(crate) fn save_remote_hosts_prefs(
        &mut self,
        prefs: RemoteHostsPreferences,
        cx: &mut Context<Self>,
    ) {
        let rt = self.state.read(cx).runtime.clone();
        match rt.set_remote_hosts_preferences(prefs) {
            Ok(saved) => {
                self.remote_hosts.prefs = saved;
                self.refresh_remote_hosts_section(cx);
            }
            Err(err) => toast(
                &self.state,
                format!("Could not save the preferences: {err}"),
                true,
                cx,
            ),
        }
    }

    pub(crate) fn toggle_all_auto_connect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        for mut rec in self.remote_hosts.hosts.clone() {
            rec.auto_connect = enabled;
            if let Err(err) = rt.upsert_remote_host(rec) {
                toast(
                    &self.state,
                    format!("Failed updating auto-connect: {err}"),
                    true,
                    cx,
                );
                break;
            }
        }
        self.reload_remote_hosts_snapshot(cx);
        self.sync_remote_hosts_to_state(cx);
        cx.notify();
    }

    pub(crate) fn update_host_record_field(
        &mut self,
        host_id: &str,
        mode: Option<SessionAccessMode>,
        policy: Option<IdleShutdownPolicy>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut rec) = self
            .remote_hosts
            .hosts
            .iter()
            .find(|h| h.host_id == host_id)
            .cloned()
        else {
            return;
        };
        if let Some(m) = mode {
            rec.max_access_mode = m;
        }
        if let Some(p) = policy {
            rec.idle_shutdown_policy = p;
            rec.always_on = p == IdleShutdownPolicy::KeepAlive;
        }
        let rt = self.state.read(cx).runtime.clone();
        let saved_id = rec.host_id.clone();
        if let Err(err) = rt.upsert_remote_host(rec) {
            toast(
                &self.state,
                format!("Could not change the computer: {err}"),
                true,
                cx,
            );
        } else {
            if let Some(m) = mode {
                cx.spawn(async move |_, _| {
                    let _ = rt
                        .sync_remote_host_max_access_mode(&saved_id, Some(m))
                        .await;
                })
                .detach();
            }
            self.reload_remote_hosts_snapshot(cx);
            self.sync_remote_hosts_to_state(cx);
        }
        cx.notify();
    }

    pub(crate) fn query_host_daemon_status(&mut self, host_id: String, cx: &mut Context<Self>) {
        if !self.remote_hosts.busy_host_ids.insert(host_id.clone()) {
            return;
        }
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.remote_host_status(&host_id).await;
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.busy_host_ids.remove(&host_id);
                match res {
                    Ok(st) => view.remote_hosts.status_panel = Some((host_id, st)),
                    Err(e) => {
                        let words = format!("Could not read the status: {e}");
                        toast(&view.state, words, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn control_host_daemon(
        &mut self,
        host_id: String,
        restart: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.remote_hosts.busy_host_ids.insert(host_id.clone()) {
            return;
        }
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = if restart {
                rt.restart_remote_host_daemon(&host_id).await.map(Some)
            } else {
                rt.stop_remote_host_daemon(&host_id, false)
                    .await
                    .map(|()| None)
            };
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.busy_host_ids.remove(&host_id);
                let name = view.remote_hosts.name_of(&host_id);
                let (words, is_error) = match res {
                    Ok(Some(st)) => {
                        view.state
                            .update(cx, |s, cx| s.spawn_remote_resync(st.host_id, cx));
                        view.remote_hosts.status_panel = Some((host_id, st));
                        (format!("Sage restarted on {name}"), false)
                    }
                    Ok(None) => {
                        view.remote_hosts.status_panel = None;
                        (format!("Sage stopped on {name}"), false)
                    }
                    Err(e) if restart => (format!("Could not restart Sage on {name}: {e}"), true),
                    Err(e) => (format!("Could not stop Sage on {name}: {e}"), true),
                };
                toast(&view.state, words, is_error, cx);
                view.reload_remote_hosts_snapshot(cx);
                view.sync_remote_hosts_to_state(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn open_repair_for_host(
        &mut self,
        rec: &RemoteHostRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wss = rec
            .routes
            .iter()
            .find_map(|r| match r {
                RemoteHostRoute::TailscaleServeWss { url } => Some(url.clone()),
                _ => None,
            })
            .unwrap_or_default();
        self.remote_hosts
            .open_pairing_modal(rec.display_name.clone(), wss, window, cx);
        cx.notify();
    }

    pub(crate) fn submit_tailscale_pairing(&mut self, cx: &mut Context<Self>) {
        let p = &self.remote_hosts.pair_form;
        let wss_url = p.wss_url.read(cx).value().trim().to_owned();
        let code = p.pairing_code.read(cx).value().trim().to_owned();
        let raw_label = p.label.read(cx).value().trim().to_owned();
        if wss_url.is_empty() || code.is_empty() {
            self.remote_hosts.pair_form.error =
                Some("Tailscale Serve URL and pairing code are required.".into());
            cx.notify();
            return;
        }
        let label = if raw_label.is_empty() {
            "Sage Desktop".into()
        } else {
            raw_label
        };
        self.remote_hosts.pair_form.submitting = true;
        self.remote_hosts.pair_form.error = None;
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.pair_tailscale_host(wss_url, code, label).await;
            let _ = this.update(cx, |view, cx| {
                view.remote_hosts.pair_form.submitting = false;
                match res {
                    Ok(rec) => {
                        view.remote_hosts.pair_open = false;
                        let words = format!("Paired {}", rec.display_name);
                        toast(&view.state, words, false, cx);
                        view.reload_remote_hosts_snapshot(cx);
                        view.sync_remote_hosts_to_state(cx);
                    }
                    Err(err) => view.remote_hosts.pair_form.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
