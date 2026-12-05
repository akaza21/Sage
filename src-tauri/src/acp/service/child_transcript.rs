use rusqlite::{OptionalExtension, params};

use crate::acp::{
    goal::NativeRead,
    ipc::ProjectionChangedV1,
    store::child_transcript::{
        ChildTranscriptScope, ChildTranscriptStoreError, load_earlier_snapshot, load_snapshot,
        persist_snapshot, verify_current_binding,
    },
};
use sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot;

use super::{AcpService, native_read::NativeReadError};

pub(crate) enum ChildTranscriptRead {
    Current(ChildTranscriptSnapshot),
    FromEarlierSession(ChildTranscriptSnapshot),
    TooLarge,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ChildTranscriptReadError {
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
    pub(crate) fn read_child_transcript(
        &self,
        scope: ChildTranscriptScope,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let (native, stored, running) = {
            let connection = self.database.connection();
            let native = observed_protocol(&connection, &scope)?;
            let stored = stores_children(&connection, &scope)?;
            let running = match verify_current_binding(&connection, &scope) {
                Ok(()) => true,
                Err(ChildTranscriptStoreError::Stale) => false,
                Err(error) => return Err(error.into()),
            };
            (native, stored, running)
        };
        if !running {
            return load_earlier_snapshot(&self.database.connection(), &scope)?
                .map(ChildTranscriptRead::FromEarlierSession)
                .ok_or(ChildTranscriptReadError::Unavailable);
        }
        // Claude Code on its SDK has no child read but streams every child
        // item to the store as it happens, so the stored transcript is current.
        if stored && !native {
            return load_snapshot(&self.database.connection(), &scope)?
                .map(ChildTranscriptRead::Current)
                .ok_or(ChildTranscriptReadError::Unavailable);
        }
        let host = self
            .host_for(&scope.owner)
            .map_err(|_| ChildTranscriptReadError::RecoveryRequired)?;
        let result = self.read_turn_pages(
            &scope.owner,
            &host,
            |cursor| NativeRead::ChildTurns {
                child_thread_id: scope.child_thread_id.clone(),
                parent_thread_id: scope.parent_thread_id.clone(),
                cursor,
            },
            false,
        );
        let snapshot = result.map(|paged| ChildTranscriptSnapshot {
            child_thread_id: scope.child_thread_id.clone(),
            parent_thread_id: scope.parent_thread_id.clone(),
            turns: paged.turns,
            retention_limited: false,
        });
        match snapshot {
            Ok(snapshot) if !snapshot.within_bounds() => Ok(ChildTranscriptRead::TooLarge),
            Ok(snapshot) => {
                match persist_snapshot(
                    &mut self.database.connection(),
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
                let merged = load_snapshot(&self.database.connection(), &scope)?
                    .ok_or(ChildTranscriptReadError::RecoveryRequired)?;
                Ok(ChildTranscriptRead::Current(merged))
            }
            Err(NativeReadError::TooLarge) => Ok(ChildTranscriptRead::TooLarge),
            Err(NativeReadError::Rejected) => Err(ChildTranscriptReadError::Rejected),
            Err(NativeReadError::Unavailable) => Err(ChildTranscriptReadError::Unavailable),
            Err(NativeReadError::RecoveryRequired) => {
                Err(ChildTranscriptReadError::RecoveryRequired)
            }
        }
    }
}

fn stores_children(
    connection: &rusqlite::Connection,
    scope: &ChildTranscriptScope,
) -> Result<bool, ChildTranscriptReadError> {
    let binding: Option<String> = connection
        .query_row(
            "SELECT binding_id FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![
                scope.owner.session_id.as_str(),
                scope.owner.project_id.as_str(),
                scope.owner.chat_id.as_str()
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(ChildTranscriptStoreError::Storage)?;
    Ok(matches!(
        binding.as_deref(),
        Some(
            crate::acp::bindings::claude::sdk::CLAUDE_SDK_BINDING_ID
                | crate::acp::bindings::standard_acp::ANTIGRAVITY_BINDING_ID
        )
    ))
}

fn observed_protocol(
    connection: &rusqlite::Connection,
    scope: &ChildTranscriptScope,
) -> Result<bool, ChildTranscriptReadError> {
    let encoded: Option<String> = connection.query_row(
        "SELECT capabilities_json FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
        params![scope.owner.session_id.as_str(), scope.owner.project_id.as_str(), scope.owner.chat_id.as_str()],
        |row| row.get(0),
    ).optional().map_err(ChildTranscriptStoreError::Storage)?;
    let Some(encoded) = encoded else {
        return Ok(false);
    };
    let value: serde_json::Value =
        serde_json::from_str(&encoded).map_err(|_| ChildTranscriptReadError::RecoveryRequired)?;
    // The debug desktop fixture replays the same pinned `thread/read` wire
    // under its own identity, so native captures can read its children.
    Ok(value
        .get("protocolVersion")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|identity| {
            sage_acp_protocol::codex_protocol::speaks_pinned_protocol(identity)
                || crate::acp::bindings::codex::is_desktop_fixture_protocol(identity)
        }))
}
