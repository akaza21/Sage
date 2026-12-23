use std::collections::HashSet;
use std::sync::Arc;

use sage_acp_store::OpenRequest;

use crate::state::WorkbenchState;

pub(super) struct Inputs {
    revision: u64,
    error: Option<String>,
    done: HashSet<String>,
    requests: Arc<[OpenRequest]>,
}

impl Inputs {
    pub(super) fn capture(state: &WorkbenchState) -> Self {
        let list = state.thread_list();
        Self {
            revision: list.revision(),
            error: list.error().map(str::to_owned),
            done: state.done_chat_ids.clone(),
            requests: state.open_requests.list().clone(),
        }
    }

    pub(super) fn still_match(&self, state: &WorkbenchState) -> bool {
        let list = state.thread_list();
        self.revision == list.revision()
            && self.error.as_deref() == list.error()
            && self.done == state.done_chat_ids
            && Arc::ptr_eq(&self.requests, state.open_requests.list())
    }
}
