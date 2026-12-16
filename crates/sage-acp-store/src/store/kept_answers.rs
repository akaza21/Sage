//! The non-secret answers a user sent to a harness question, kept with the
//! request as one bounded session fact so the settled row can show them.
//! The protocol crate decides what is kept (`UserInputRequest::kept_answers`);
//! secret answers never reach this module.

use rusqlite::{OptionalExtension, Transaction, params};
use sage_acp_protocol::{
    contract::{ProjectionRevision, SafeText, SageServerRequestId},
    intent::user_input::UserInputAnswers,
};

use super::{RequestStateCommand, StoreError, facts::append_fact_payload};

const KIND: &str = "permissionAnswers";
const DENY_NOTE_KIND: &str = "permissionDenyNote";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeptAnswersFact {
    kind: String,
    entity_id: String,
    answers: UserInputAnswers,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UserDenyNoteFact {
    kind: String,
    entity_id: String,
    note: SafeText<2048>,
}

/// Records the command's kept answers beside its request state.
pub(super) fn append(
    transaction: &Transaction<'_>,
    command: &RequestStateCommand,
    projection: ProjectionRevision,
) -> Result<(), StoreError> {
    if let Some(answers) = command.kept_answers.clone() {
        let payload = serde_json::to_string(&KeptAnswersFact {
            kind: KIND.into(),
            entity_id: command.request_id.as_str().into(),
            answers,
        })
        .map_err(|_| StoreError::Corrupt("kept answers serialization"))?;
        append_fact_payload(
            transaction,
            command.project_id.as_str(),
            command.chat_id.as_str(),
            command.session_id.as_str(),
            Some(command.turn_id.as_str()),
            KIND,
            &payload,
            projection,
            command.now_millis,
        )?;
    }
    if let Some(note) = command.user_deny_note.clone() {
        let payload = serde_json::to_string(&UserDenyNoteFact {
            kind: DENY_NOTE_KIND.into(),
            entity_id: command.request_id.as_str().into(),
            note,
        })
        .map_err(|_| StoreError::Corrupt("user deny note serialization"))?;
        append_fact_payload(
            transaction,
            command.project_id.as_str(),
            command.chat_id.as_str(),
            command.session_id.as_str(),
            Some(command.turn_id.as_str()),
            DENY_NOTE_KIND,
            &payload,
            projection,
            command.now_millis,
        )?;
    }
    Ok(())
}

/// The user's submitted refusal note for one request, if any (`BB3`).
pub(super) fn read_deny_note(
    connection: &rusqlite::Connection,
    session_id: &str,
    request_id: &SageServerRequestId,
) -> Result<Option<SafeText<2048>>, StoreError> {
    let payload: Option<String> = connection
        .query_row(
            "SELECT payload_json FROM session_facts
             WHERE session_id=?1 AND kind=?2 AND json_extract(payload_json,'$.entityId')=?3
             ORDER BY sequence DESC LIMIT 1",
            params![session_id, DENY_NOTE_KIND, request_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    payload
        .map(|payload| {
            serde_json::from_str::<UserDenyNoteFact>(&payload)
                .map(|fact| fact.note)
                .map_err(|_| StoreError::Corrupt("user deny note fact"))
        })
        .transpose()
}

/// The answers kept for one request, if any.
pub(super) fn read(
    connection: &rusqlite::Connection,
    session_id: &str,
    request_id: &SageServerRequestId,
) -> Result<Option<UserInputAnswers>, StoreError> {
    let payload: Option<String> = connection
        .query_row(
            "SELECT payload_json FROM session_facts
             WHERE session_id=?1 AND kind=?2 AND json_extract(payload_json,'$.entityId')=?3
             ORDER BY sequence DESC LIMIT 1",
            params![session_id, KIND, request_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    payload
        .map(|payload| {
            serde_json::from_str::<KeptAnswersFact>(&payload)
                .map(|fact| fact.answers)
                .map_err(|_| StoreError::Corrupt("kept answers fact"))
        })
        .transpose()
}

/// The kept answers of one request, for tests outside the store.
#[cfg(any(test, feature = "test-support"))]
pub fn read_for_tests(
    connection: &rusqlite::Connection,
    session_id: &str,
    request_id: &SageServerRequestId,
) -> Option<UserInputAnswers> {
    read(connection, session_id, request_id).expect("kept answers")
}
