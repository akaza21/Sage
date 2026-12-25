//! A resumed session records its live negotiation; only duplicate commits
//! within the same runtime epoch must match its recorded capabilities.

use rusqlite::Connection;

use super::{
    test_fixtures::{chat, live_session, project},
    *,
};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::{CapabilitySnapshotV1, ExternalId},
    lifecycle::SessionState,
    scheduler::RuntimeOwner,
};

const OLD_CODEX: &str = r#"{"schemaVersion":1,"protocolVersion":"codex-app-server-observed-0.167.1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":true,"promptResources":true,"promptImages":true,"cancel":false,"rewind":{"effects":{"conversation":false,"files":false},"targets":"latestTurn","forkAt":false,"onResume":false},"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
const NEW_CODEX: &str = r#"{"schemaVersion":1,"protocolVersion":"codex-app-server-observed-0.167.1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"promptResources":true,"promptImages":true,"cancel":true,"rewind":{"effects":{"conversation":true,"files":false},"targets":"anyTurn","forkAt":true,"onResume":false},"nativeSessionCompact":true,"nativeSessionImport":true,"nativeReview":true,"nativeBackgroundTerminals":true,"activeTurnSteer":true,"childConversationProjection":false,"childTranscriptRead":true,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;

fn session() -> SageAgentSessionId {
    SageAgentSessionId::parse("session-one").unwrap()
}

/// A parked session with the `stored` capabilities, started again.
fn restarted(stored: &str) -> Connection {
    let mut connection = live_session();
    connection
        .execute("UPDATE agent_sessions SET capabilities_json=?1", [stored])
        .unwrap();
    let park = ParkSessionCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: session(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        exit_kind: RequiredText::new("exitKind", "idleAfterTurn").unwrap(),
        now_millis: 10,
    };
    let parked = park_session_after_zero_process(&mut connection, park).unwrap();
    let activate = ActivateSessionCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: session(),
            runtime_epoch: RuntimeEpoch::new(2).unwrap(),
        },
        expected_projection_revision: parked.projection_revision,
        client_intent_id: ClientIntentId::parse("activate").unwrap(),
        artifact_digest: "d".repeat(64),
        now_millis: 20,
    };
    activate_session(&mut connection, activate).unwrap();
    connection
}

fn complete(
    connection: &mut Connection,
    external: &str,
    capabilities: &str,
) -> Result<SessionMutation, StoreError> {
    let command = CompleteActivationCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: session(),
            runtime_epoch: RuntimeEpoch::new(2).unwrap(),
        },
        binding_digest: "a".repeat(64),
        artifact_digest: "d".repeat(64),
        external_session_id: ExternalId::new("external", external).unwrap(),
        capabilities_json: capabilities.into(),
        now_millis: 25,
    };
    complete_activation(connection, command)
}

fn stored_capabilities(connection: &Connection) -> String {
    connection
        .query_row("SELECT capabilities_json FROM agent_sessions", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn a_resume_records_whatever_the_harness_negotiates() {
    for (stored, negotiated) in [
        (OLD_CODEX, NEW_CODEX.to_owned()),
        (
            NEW_CODEX,
            NEW_CODEX.replace("\"cancel\":true", "\"cancel\":false"),
        ),
        (NEW_CODEX, NEW_CODEX.replace("0.167.1", "0.168.0")),
        (
            NEW_CODEX,
            NEW_CODEX.replace("\"modelCount\":0", "\"modelCount\":5"),
        ),
    ] {
        let mut connection = restarted(stored);
        let resumed = complete(&mut connection, "adapter-session", &negotiated).unwrap();
        assert_eq!(resumed.state, SessionState::Ready, "{negotiated}");
        assert_eq!(stored_capabilities(&connection), negotiated);
        let page = load_chat_page(&connection, project(), chat(), None).unwrap();
        let expected: CapabilitySnapshotV1 = serde_json::from_str(&negotiated).unwrap();
        assert_eq!(page.sessions.as_slice()[0].capabilities, expected);
    }
}

#[test]
fn a_foreign_or_invalid_negotiation_is_refused_and_can_be_retried() {
    let mut connection = restarted(OLD_CODEX);
    assert!(matches!(
        complete(&mut connection, "other-thread", NEW_CODEX),
        Err(StoreError::Conflict("activationResume"))
    ));
    for (valid, invalid) in [
        (NEW_CODEX, "not json"),
        ("\"cancel\":true", "\"cancel\":\"yes\""),
        ("\"schemaVersion\":1", "\"schemaVersion\":2"),
        ("\"modelCount\":0", "\"modelCount\":129"),
    ] {
        let negotiated = NEW_CODEX.replace(valid, invalid);
        assert!(
            matches!(
                complete(&mut connection, "adapter-session", &negotiated),
                Err(StoreError::Corrupt("activation result"))
            ),
            "{invalid}"
        );
    }
    assert_eq!(stored_capabilities(&connection), OLD_CODEX);
    complete(&mut connection, "adapter-session", NEW_CODEX).unwrap();
}

#[test]
fn a_repeated_commit_must_match_the_running_epochs_negotiation() {
    let mut connection = restarted(OLD_CODEX);
    let resumed = complete(&mut connection, "adapter-session", NEW_CODEX).unwrap();
    let repeated = complete(&mut connection, "adapter-session", NEW_CODEX).unwrap();
    assert_eq!(repeated.disposition, MutationDisposition::Duplicate);
    assert_eq!(repeated.projection_revision, resumed.projection_revision);
    let gained = NEW_CODEX.replace("\"closeSession\":false", "\"closeSession\":true");
    for changed in [OLD_CODEX, &gained] {
        assert!(matches!(
            complete(&mut connection, "adapter-session", changed),
            Err(StoreError::Conflict("activationResult"))
        ));
    }
    assert_eq!(stored_capabilities(&connection), NEW_CODEX);
}

#[test]
fn the_database_refuses_to_change_a_sessions_identity() {
    let refuse = |connection: &Connection, assignment: &str| {
        let sql = format!("UPDATE agent_sessions SET {assignment}");
        let error = connection.execute(&sql, []).unwrap_err().to_string();
        assert!(
            error.contains("agent session identity is immutable"),
            "{assignment}: {error}"
        );
    };
    let mut connection = restarted(OLD_CODEX);
    let resume = format!("state='ready',capabilities_json='{NEW_CODEX}'");
    for assignment in [
        "external_session_id='other-thread'",
        "harness_version='2.0.0'",
        "binding_digest=printf('%064d',0)",
        "binding_id='other-binding'",
        "model_id='other-model'",
        "created_at=-1",
        "legacy=1",
        "ordinal=1",
    ] {
        refuse(&connection, &format!("{resume},{assignment}"));
    }
    refuse(&connection, "state='ready',capabilities_json='not json'");
    refuse(&connection, &format!("capabilities_json='{NEW_CODEX}'"));

    complete(&mut connection, "adapter-session", OLD_CODEX).unwrap();
    let refresh = format!("capabilities_json='{NEW_CODEX}'");
    refuse(&connection, &format!("{refresh},state='active'"));
    refuse(
        &connection,
        &format!("{refresh},external_session_id='other-thread'"),
    );
    refuse(&connection, "capabilities_json='not json'");
    connection
        .execute(&format!("UPDATE agent_sessions SET {refresh}"), [])
        .unwrap();
    assert_eq!(stored_capabilities(&connection), NEW_CODEX);
}
