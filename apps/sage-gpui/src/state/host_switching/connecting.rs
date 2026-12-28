//! Connecting saved computers, and trying again after a failure.

use std::time::Duration;

use gpui::Context;
use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_workbench_store::RemoteHostRecord;

use crate::runtime::friendly_connect_error;
use crate::state::WorkbenchState;

const FIRST_RETRY_PAUSE: Duration = Duration::from_secs(5);
const MAX_RETRY_DOUBLINGS: u32 = 6;
const MAX_DOUBLINGS_IN_THE_WAY: u32 = 2;

impl WorkbenchState {
    pub fn select_or_connect_saved_host(&mut self, host_id: String, cx: &mut Context<Self>) {
        if let Ok(iid) = HostInstanceId::parse(&host_id) {
            return self.switch_host(HostId::Remote(iid), cx);
        }
        let name = self
            .hosts
            .records
            .iter()
            .find(|r| r.host_id == host_id)
            .map_or_else(|| host_id.clone(), |r| r.display_name.clone());
        self.hosts.chosen_when_ready = Some(host_id.clone());
        self.connect_host_key(host_id, name, 0, cx);
    }

    pub(crate) fn connect_and_sync_remote_host(
        &mut self,
        iid: HostInstanceId,
        cx: &mut Context<Self>,
    ) {
        let Some(rec) = self.hosts.record_for(iid).cloned() else {
            return;
        };
        self.connect_host_key(rec.host_id, rec.display_name, 0, cx);
    }

    fn connect_host_key(
        &mut self,
        host_key: String,
        display_name: String,
        earlier_tries: u32,
        cx: &mut Context<Self>,
    ) {
        self.runtime.register_transport_notice_sink();
        let was_in_the_way = matches!(
            self.runtime.host_connection_state(&host_key),
            HostConnectionState::Failed {
                error: HostConnectError::HelperInTheWay(_)
            }
        );
        let is_wanted_now = earlier_tries == 0;
        let may_ask = is_wanted_now || !was_in_the_way;
        if is_wanted_now {
            self.hosts.asked_to_connect.insert(host_key.clone());
        }
        self.runtime.mark_host_connecting(&host_key);
        self.refresh_host_registry();
        self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
        cx.notify();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .connect_remote_host(&host_key, may_ask, is_wanted_now)
                .await;
            let _ = this.update(cx, |s, cx| {
                if is_wanted_now {
                    s.hosts.asked_to_connect.remove(&host_key);
                }
                s.refresh_host_registry();
                let chosen = &mut s.hosts.chosen_when_ready;
                let state = s.runtime.host_connection_state(&host_key);
                let is_tried = state.is_connecting()
                    || matches!(
                        state,
                        HostConnectionState::Failed {
                            error: HostConnectError::HelperInTheWay(_)
                        }
                    );
                let is_chosen = chosen.as_ref() == Some(&host_key);
                if is_chosen && !(matches!(res, Ok(None)) && is_tried) {
                    *chosen = None;
                }
                match res {
                    Ok(None) => {}
                    Ok(Some(rec)) => {
                        if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                            if is_chosen {
                                s.switch_host(HostId::Remote(iid), cx);
                            } else {
                                s.spawn_remote_resync(iid, cx);
                            }
                        }
                    }
                    Err(_) if s.is_connected_key(&host_key) => {}
                    Err(HostConnectError::SignInCancelled) => {
                        s.hosts.connect_retries.remove(&host_key);
                        if s.is_active_key(&host_key) {
                            s.bootstrap_error = Some(format!("Not signed in to {display_name}."));
                            s.bootstrap_loaded = true;
                        }
                    }
                    Err(error) => {
                        let friendly = friendly_connect_error(&display_name, &error.to_string());
                        if s.is_active_key(&host_key) {
                            s.bootstrap_error = Some(friendly.clone());
                            s.bootstrap_loaded = true;
                        }
                        if earlier_tries == 0 {
                            s.push_toast(friendly, true);
                        }
                        s.connect_later(&host_key, earlier_tries, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn connect_later(&mut self, host_id: &str, earlier_tries: u32, cx: &mut Context<Self>) {
        let HostConnectionState::Failed { error } = self.runtime.host_connection_state(host_id)
        else {
            return;
        };
        let record = self.hosts.records.iter().find(|r| r.host_id == host_id);
        let Some(record) = record.filter(|_| !error.needs_a_person()).cloned() else {
            return;
        };
        let ends_soon = matches!(
            error,
            HostConnectError::HelperInTheWay(reason) if reason != HelperInTheWay::Newer
        );
        let most_doublings = if ends_soon {
            MAX_DOUBLINGS_IN_THE_WAY
        } else if record.auto_connect || self.is_active_key(host_id) {
            MAX_RETRY_DOUBLINGS
        } else {
            return;
        };
        let pause = FIRST_RETRY_PAUSE * 2_u32.pow(earlier_tries.min(most_doublings));
        let retry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let _ = this.update(cx, |s, cx| {
                s.connect_again(record, earlier_tries + 1, cx);
            });
        });
        self.hosts.connect_retries.insert(host_id.to_owned(), retry);
    }

    pub(crate) fn is_connecting_by_itself(&self, host_id: &str) -> bool {
        self.hosts.connect_retries.contains_key(host_id)
    }

    fn connect_again(&mut self, record: RemoteHostRecord, tries: u32, cx: &mut Context<Self>) {
        self.connect_host_key(record.host_id, record.display_name, tries, cx);
    }

    pub(crate) fn hurry_remote_connections(&mut self, cx: &mut Context<Self>) {
        self.runtime.check_connections();
        let waiting = std::mem::take(&mut self.hosts.connect_retries);
        let records = self.hosts.records.iter();
        let due: Vec<_> = records
            .filter(|record| waiting.contains_key(&record.host_id))
            .cloned()
            .collect();
        for record in due {
            self.connect_again(record, 1, cx);
        }
    }

    pub(crate) fn show_sign_in_question(&mut self, cx: &mut Context<Self>) {
        self.hosts.sign_in_question = self.runtime.sign_in_question();
        cx.notify();
    }

    fn is_active_key(&self, host_key: &str) -> bool {
        HostInstanceId::parse(host_key)
            .is_ok_and(|iid| self.active_host_id() == HostId::Remote(iid))
    }

    fn is_connected_key(&self, host_key: &str) -> bool {
        HostInstanceId::parse(host_key).is_ok_and(|iid| self.runtime.is_remote_host_connected(iid))
    }
}
