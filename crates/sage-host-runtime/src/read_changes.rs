//! Repeated reads by a remote client: remembers each client's last answers and replies with the difference.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::rpc::{
    ChangedRead, HostRequest, HostResponse, HostRpcError, MAX_KEPT_READS,
};
use serde_json::Value;
use uuid::Uuid;

use crate::git_wire_repository::invalid;
use crate::local_engine::LocalHostEngine;

struct KeptRead {
    read: HostRequest,
    version: u64,
    answer: Value,
}

#[derive(Default)]
pub(crate) struct KeptReads(Mutex<HashMap<String, VecDeque<KeptRead>>>);

impl KeptReads {
    pub(crate) fn forget_client(&self, client_id: &str) {
        lock(&self.0).remove(client_id);
    }

    fn take(&self, client_id: &str, read: &HostRequest) -> Option<KeptRead> {
        let mut clients = lock(&self.0);
        let kept = clients.get_mut(client_id)?;
        let at = kept.iter().position(|kept| kept.read == *read)?;
        kept.remove(at)
    }

    fn keep(&self, client_id: &str, read: KeptRead) {
        let mut clients = lock(&self.0);
        let kept = clients.entry(client_id.to_owned()).or_default();
        kept.retain(|other| other.read != read.read);
        kept.push_back(read);
        if kept.len() > MAX_KEPT_READS {
            kept.pop_front();
        }
    }
}

impl LocalHostEngine {
    pub(crate) async fn read_changes(
        self: &Arc<Self>,
        client_id: &str,
        read: HostRequest,
        since: Option<u64>,
    ) -> Result<HostResponse, HostRpcError> {
        if !read.is_repeated_read() {
            return Err(invalid("only repeated reads can be answered with changes"));
        }
        let answer = Box::pin(self.dispatch(client_id, read.clone())).await?;
        let answer = serde_json::to_value(answer).map_err(invalid)?;
        let version = Uuid::new_v4().as_u64_pair().0;
        let kept = (self.inner.kept_reads.take(client_id, &read))
            .filter(|kept| since == Some(kept.version));
        let changes = match kept {
            Some(kept) => JsonPatch::between(&kept.answer, &answer),
            None => JsonPatch::whole(answer.clone()),
        };
        self.inner.kept_reads.keep(
            client_id,
            KeptRead {
                read,
                version,
                answer,
            },
        );
        Ok(HostResponse::ChangedSince(ChangedRead { version, changes }))
    }
}
