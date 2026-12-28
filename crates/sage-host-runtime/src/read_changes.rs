//! Repeated reads by a remote client, answered with what changed since its last answer.

use std::sync::Arc;

use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::rpc::{ChangedRead, HostRequest, HostResponse, HostRpcError};
use uuid::Uuid;

use crate::git_wire_repository::invalid;
use crate::kept_reads::KeptRead;
use crate::local_engine::LocalHostEngine;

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
