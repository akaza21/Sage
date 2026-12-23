use sage_acp_core::NativeRead;
use sage_acp_core::ProjectionChangedV1;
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
    #[error("the native child transcript read was rejected")]
    Rejected,
    #[error("the child transcript is unavailable for this owner")]
    Unavailable,
    #[error("the child transcript binding changed during the read")]
    Stale,
    #[error("the native read requires recovery")]
    RecoveryRequired,
    #[error(transparent)]
    Store(#[from] ChildTranscriptStoreError),
}

impl AcpService {
    pub fn read_child_transcript(
        &self,
        scope: ChildTranscriptScope,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let (capabilities_json, binding_id, running) =
            match probe_child_transcript(&self.database, &scope) {
                Ok(probe) => probe,
                Err(ChildTranscriptStoreError::Projection(_)) => {
                    return Err(ChildTranscriptReadError::RecoveryRequired);
                }
                Err(error) => return Err(error.into()),
            };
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
        let snapshot = answer.map(|paged| ChildTranscriptSnapshot {
            child_thread_id: scope.child_thread_id.clone(),
            parent_thread_id: scope.parent_thread_id.clone(),
            turns: paged.turns,
            retention_limited: false,
        });
        match snapshot {
            Ok(snapshot) if !snapshot.within_bounds() => Ok(ChildTranscriptRead::TooLarge),
            Ok(snapshot) => {
                match persist_snapshot(
                    &self.database,
                    &scope,
                    &snapshot,
                    sage_core::time::now_millis(),
                ) {
                    Ok(Some(projection_revision)) => {
                        let _ = self.publisher.publish_committed(ProjectionChangedV1 {
                            project_id: scope.owner.project_id.clone(),
                            chat_id: scope.owner.chat_id.clone(),
                            session_id: scope.owner.session_id.clone(),
                            projection_revision,
                            child_projection_epoch: 0,
                        });
                    }
                    Ok(None) => {}
                    Err(ChildTranscriptStoreError::Capacity) => {
                        return Ok(ChildTranscriptRead::TooLarge);
                    }
                    Err(ChildTranscriptStoreError::Stale) => {
                        return Err(ChildTranscriptReadError::Stale);
                    }
                    Err(error) => return Err(ChildTranscriptReadError::Store(error)),
                }
                let merged = load_snapshot(&self.database, &scope)?
                    .ok_or(ChildTranscriptReadError::RecoveryRequired)?;
                Ok(ChildTranscriptRead::Current(merged))
            }
            Err(NativeReadError::TooLarge) => Ok(ChildTranscriptRead::TooLarge),
            Err(error) => load_snapshot(&self.database, &scope)?
                .map(ChildTranscriptRead::Current)
                .ok_or(match error {
                    NativeReadError::Rejected => ChildTranscriptReadError::Rejected,
                    NativeReadError::Unavailable => ChildTranscriptReadError::Unavailable,
                    _ => ChildTranscriptReadError::RecoveryRequired,
                }),
        }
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
        .is_some_and(|identity| {
            sage_acp_protocol::codex_protocol::speaks_pinned_protocol(identity)
                || sage_binding_codex::is_desktop_fixture_protocol(identity)
        }))
}
