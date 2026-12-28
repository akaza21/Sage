//! The last answers each remote client got, so that the next answer can be only the difference.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use sage_core::sync::lock;
use sage_host_protocol::rpc::{HostRequest, MAX_KEPT_READS};
use serde_json::Value;

pub(crate) struct KeptRead {
    pub(crate) read: HostRequest,
    pub(crate) version: u64,
    pub(crate) answer: Value,
}

#[derive(Default)]
pub(crate) struct KeptReads(Mutex<HashMap<String, VecDeque<KeptRead>>>);

impl KeptReads {
    pub(crate) fn forget_client(&self, client_id: &str) {
        lock(&self.0).remove(client_id);
    }

    pub(crate) fn take(&self, client_id: &str, read: &HostRequest) -> Option<KeptRead> {
        let mut clients = lock(&self.0);
        let kept = clients.get_mut(client_id)?;
        let at = kept.iter().position(|kept| kept.read == *read)?;
        kept.remove(at)
    }

    pub(crate) fn keep(&self, client_id: &str, read: KeptRead) {
        let mut clients = lock(&self.0);
        let kept = clients.entry(client_id.to_owned()).or_default();
        kept.retain(|other| other.read != read.read);
        kept.push_back(read);
        if kept.len() > MAX_KEPT_READS {
            kept.pop_front();
        }
    }
}
