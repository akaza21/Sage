use sage_acp_core::NativeRead;
use sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot;
use sage_acp_store::{
    ChildTranscriptScope, ChildTranscriptStoreError, load_earlier_snapshot, load_snapshot,
    persist_snapshot, probe_child_transcript,
};

use super::{AcpService, native_read::NativeReadError};

pub enum ChildTranscriptRead {
    Current(ChildTranscriptSnapshot),
    FromEarlierSession(ChildTranscriptSnapshot),
    TooLarge,
}

#[derive(Debug, thiserror::Error)]
pub enum ChildTranscriptReadError {
    #[error("The agent did not hand over the messages of this subagent.")]
    Rejected,
    #[error("Sage has no copy of the messages of this subagent.")]
    Unavailable,
    #[error("The agent restarted while Sage read the messages of this subagent. Open it again.")]
    Stale,
    #[error("The agent could not be asked for the messages of this subagent. Open it again.")]
    RecoveryRequired,
    #[error("Sage could not read the messages of this subagent. Open it again.")]
    Store(#[from] ChildTranscriptStoreError),
}

impl AcpService {
    pub fn read_child_transcript(
        &self,
        scope: ChildTranscriptScope,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let (capabilities_json, binding_id, running) =
            probe_child_transcript(&self.database, &scope).map_err(|error| match error {
                ChildTranscriptStoreError::Projection(_) => {
                    ChildTranscriptReadError::RecoveryRequired
                }
                error => error.into(),
            })?;
        let native = observed_protocol(capabilities_json)?;
        let stored = stores_children(binding_id);
        if !running {
            return load_earlier_snapshot(&self.database, &scope)?
                .map(ChildTranscriptRead::FromEarlierSession)
                .ok_or(ChildTranscriptReadError::Unavailable);
        }
        if stored && !native {
            return load_snapshot(&self.database, &scope)?
                .map(ChildTranscriptRead::Current)
                .ok_or(ChildTranscriptReadError::Unavailable);
        }
        let answer = self
            .host_for(&scope.owner)
            .map_err(|_| NativeReadError::RecoveryRequired)
            .and_then(|host| {
                self.read_turn_pages(
                    &scope.owner,
                    &host,
                    |cursor| NativeRead::ChildTurns {
                        child_thread_id: scope.child_thread_id.clone(),
                        parent_thread_id: scope.parent_thread_id.clone(),
                        cursor,
                    },
                    false,
                )
            });
        let paged = match answer {
            Ok(paged) => paged,
            Err(NativeReadError::TooLarge) => return Ok(ChildTranscriptRead::TooLarge),
            Err(error) => {
                return load_snapshot(&self.database, &scope)?
                    .map(ChildTranscriptRead::Current)
                    .ok_or(match error {
                        NativeReadError::Rejected => ChildTranscriptReadError::Rejected,
                        NativeReadError::Unavailable => ChildTranscriptReadError::Unavailable,
                        _ => ChildTranscriptReadError::RecoveryRequired,
                    });
            }
        };
        let snapshot = ChildTranscriptSnapshot {
            child_thread_id: scope.child_thread_id.clone(),
            parent_thread_id: scope.parent_thread_id.clone(),
            turns: paged.turns,
            retention_limited: false,
        };
        if !snapshot.within_bounds() {
            return Ok(ChildTranscriptRead::TooLarge);
        }
        let now = sage_core::time::now_millis();
        match persist_snapshot(&self.database, &scope, &snapshot, now) {
            Ok(Some(revision)) => self.publish(&scope.owner, revision),
            Ok(None) => {}
            Err(ChildTranscriptStoreError::Capacity) => return Ok(ChildTranscriptRead::TooLarge),
            Err(ChildTranscriptStoreError::Stale) => return Err(ChildTranscriptReadError::Stale),
            Err(error) => return Err(error.into()),
        }
        load_snapshot(&self.database, &scope)?
            .map(ChildTranscriptRead::Current)
            .ok_or(ChildTranscriptReadError::RecoveryRequired)
    }
}

fn stores_children(binding: Option<String>) -> bool {
    matches!(
        binding.as_deref(),
        Some(
            sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID
                | sage_binding_acp::ANTIGRAVITY_BINDING_ID
        )
    )
}

fn observed_protocol(encoded: Option<String>) -> Result<bool, ChildTranscriptReadError> {
    let Some(encoded) = encoded else {
        return Ok(false);
    };
    let value: serde_json::Value =
        serde_json::from_str(&encoded).map_err(|_| ChildTranscriptReadError::RecoveryRequired)?;
    Ok(value
        .get("protocolVersion")
        .and_then(serde_json::Value::as_str)
        .is_some_and(sage_acp_protocol::codex_protocol::speaks_pinned_protocol))
}
