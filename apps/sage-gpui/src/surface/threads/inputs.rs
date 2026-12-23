use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_store::OpenRequest;

use crate::state::WorkbenchState;

pub(in crate::surface) struct Inputs {
    revision: u64,
    loaded: bool,
    error: Option<String>,
    pull_requests: u64,
    done: HashSet<String>,
    failed_sends: HashMap<String, String>,
    requests: Arc<[OpenRequest]>,
}

impl Inputs {
    pub(in crate::surface) fn capture(state: &WorkbenchState) -> Self {
        let list = state.thread_list();
        Self {
            revision: list.revision(),
            loaded: list.loaded(),
            error: list.error().map(str::to_owned),
            pull_requests: state.pr_revision,
            done: state.done_chat_ids.clone(),
            failed_sends: state.last_send_errors.clone(),
            requests: state.open_requests.list().clone(),
        }
    }

    pub(in crate::surface) fn still_match(&self, state: &WorkbenchState) -> bool {
        let list = state.thread_list();
        self.revision == list.revision()
            && self.loaded == list.loaded()
            && self.error.as_deref() == list.error()
            && self.pull_requests == state.pr_revision
            && self.done == state.done_chat_ids
            && self.failed_sends == state.last_send_errors
            && Arc::ptr_eq(&self.requests, state.open_requests.list())
    }
}
