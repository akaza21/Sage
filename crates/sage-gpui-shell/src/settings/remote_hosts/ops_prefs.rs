//! Preferences, per-host policy updates, daemon control, and Tailscale pairing actions (`M2b`).

use gpui::{Context, Window};
use sage_core::text::counted;
use sage_host_protocol::rpc::HostStatusResponse;
use sage_workbench_store::{RemoteHostRecord, RemoteHostRoute, RemoteHostsPreferences};

use crate::settings::SettingsView;
use sage_gpui_core::ui::toast;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DaemonControl {
    Restart,
    Stop,
    StopAnyway,
}

fn stop_anyway_question(status: Option<&HostStatusResponse>) -> String {
    let running = status.map_or_else(Vec::new, |status| {
        let other_apps = status.connected_clients.saturating_sub(1);
        [
            (status.active_turns, "working agent"),
            (status.active_ptys, "open terminal"),
            (other_apps, "other connected app"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| counted(count as usize, noun))
        .collect()
    });
    match running.as_slice() {
        [] => "Sage there is still in use. Stop it anyway?".to_owned(),
        running => format!("Still in use: {}. Stop it anyway?", running.join(", ")),
    }
}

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

    pub(crate) fn change_saved_host(
        &mut self,
        host_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut RemoteHostRecord),
    ) {
        let saved = self.remote_hosts.hosts.iter();
        let Some(old) = saved.clone().find(|host| host.host_id == host_id) else {
            return;
        };
        let mut rec = old.clone();
        change(&mut rec);
        let new_limit = (rec.max_access_mode != old.max_access_mode).then_some(rec.max_access_mode);
        let rt = self.state.read(cx).runtime.clone();
        match rt.upsert_remote_host(rec) {
            Ok(saved) => {
                if new_limit.is_some() {
                    cx.spawn(async move |_, _| {
                        let _ = rt
                            .sync_remote_host_max_access_mode(&saved.host_id, new_limit)
                            .await;
                    })
                    .detach();
                }
                self.reload_remote_hosts_snapshot(cx);
                self.sync_remote_hosts_to_state(cx);
            }
            Err(err) => {
                let words = format!("Could not change the host: {err}");
                toast(&self.state, words, true, cx);
            }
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
        control: DaemonControl,
        cx: &mut Context<Self>,
    ) {
        if !self.remote_hosts.busy_host_ids.insert(host_id.clone()) {
            return;
        }
        self.remote_hosts.tested = None;
        self.remote_hosts.confirm_stop = None;
        let restart = control == DaemonControl::Restart;
        let rt = self.state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = if restart {
                rt.restart_remote_host_daemon(&host_id).await.map(Some)
            } else {
                let force = control == DaemonControl::StopAnyway;
                match rt.stop_remote_host_daemon(&host_id, force).await {
                    Ok(true) => Ok(None),
                    Ok(false) => {
                        let status = rt.remote_host_status(&host_id).await;
                        let _ = this.update(cx, |view, cx| {
                            view.remote_hosts.busy_host_ids.remove(&host_id);
                            let question = stop_anyway_question(status.ok().as_ref());
                            view.remote_hosts.confirm_stop = Some((host_id, question));
                            cx.notify();
                        });
                        return;
                    }
                    Err(error) => Err(error),
                }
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
                        (format!("Sage on {name} has stopped."), false)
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
        self.show_remote_form(cx);
    }

    /// The form opens at the top of the page, away from the button of a computer further down.
    pub(super) fn show_remote_form(&self, cx: &mut Context<Self>) {
        self.section_scroll.set_offset(gpui::Point::default());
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
                    Err(err) => view.remote_hosts.pair_form.error = Some(err.public_message()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
