use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_store::OpenRequest;
use sage_host_protocol::id::HostId;

use sage_gpui_core::state::WorkbenchState;

pub(in crate::surface) struct Inputs {
    revision: u64,
    loaded: bool,
    error: Option<String>,
    pull_requests: u64,
    done: HashSet<String>,
    failed_sends: HashMap<String, String>,
    starting: Vec<String>,
    requests: Arc<[OpenRequest]>,
    active_host_id: HostId,
    hosts_revision: u64,
    open_requests_revision: u64,
    connected_hosts: Vec<(HostId, bool)>,
}

impl Inputs {
    pub(in crate::surface) fn capture(state: &WorkbenchState) -> Self {
        let list = state.thread_list();
        let connected_hosts = state
            .all_known_hosts()
            .into_iter()
            .map(|h| (h, state.is_host_connected(&h)))
            .collect();
        Self {
            revision: list.revision(),
            loaded: list.loaded(),
            error: list.error().map(str::to_owned),
            pull_requests: state.pr_revision,
            done: state.done_chat_ids.clone(),
            failed_sends: state.last_send_errors.clone(),
            starting: starting_chats(state).cloned().collect(),
            requests: state.open_requests.list().clone(),
            active_host_id: state.active_host_id(),
            hosts_revision: state.hosts.hosts_revision,
            open_requests_revision: state.hosts.open_requests_revision,
            connected_hosts,
        }
    }

    pub(in crate::surface) fn still_match(&self, state: &WorkbenchState) -> bool {
        self.revision == state.thread_list().revision() && self.non_revision_inputs_match(state)
    }

    /// True when only `ThreadList::revision()` advanced (enabling O(delta) in-place patching `#1395`).
    pub(in crate::surface) fn only_thread_list_changed(&self, state: &WorkbenchState) -> bool {
        self.revision != state.thread_list().revision() && self.non_revision_inputs_match(state)
    }

    fn non_revision_inputs_match(&self, state: &WorkbenchState) -> bool {
        let list = state.thread_list();
        let host_match = self.active_host_id == state.active_host_id()
            && self.hosts_revision == state.hosts.hosts_revision
            && self.open_requests_revision == state.hosts.open_requests_revision
            && self
                .connected_hosts
                .iter()
                .all(|(h, was)| *was == state.is_host_connected(h));
        self.loaded == list.loaded()
            && self.error.as_deref() == list.error()
            && self.pull_requests == state.pr_revision
            && self.done == state.done_chat_ids
            && self.failed_sends == state.last_send_errors
            && self.starting.iter().eq(starting_chats(state))
            && Arc::ptr_eq(&self.requests, state.open_requests.list())
            && host_match
    }
}

fn starting_chats(state: &WorkbenchState) -> impl Iterator<Item = &String> {
    let not_started = (state.thread_list().rows().iter()).filter(|row| row.rail.is_none());
    not_started
        .flat_map(|row| &row.chat_ids)
        .filter(|chat| state.is_chat_busy(chat))
}
