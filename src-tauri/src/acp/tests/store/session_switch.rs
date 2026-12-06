use crate::acp::store::session_switch::*;
use crate::acp::store::{MutationDisposition, StoreError, sessions::PENDING_CAPABILITIES_JSON};
use crate::acp::{
    service::handoff_context::attach_harness_switch_context,
    store::{
        ActivateSessionCommand, CompleteActivationCommand, PrepareTurnCommand, StartSessionCommand,
        activate_session, complete_activation, prepare_turn, start_session,
    },
    transcript_quote::Prompt,
};
use crate::project_registry::create::ProjectCreateStore;
use crate::workbench_persistence::store::WorkbenchStore;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SageChatId, SageProjectId,
    },
    intent::{BindingId, CapabilitySnapshotV1, ExternalId, ModelId},
};

fn seed_chat() -> (sage_db::database::Database, SageProjectId, SageChatId) {
    let root = std::env::temp_dir().join(format!("sage-switch-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let chat = database
        .bootstrap_snapshot()
        .unwrap()
        .active_tab_id
        .unwrap();
    (
        database,
        SageProjectId::parse(&project.id).unwrap(),
        SageChatId::parse(&chat).unwrap(),
    )
}

#[test]
fn replace_session_head_closes_idle_head_records_switch_and_carries_redacted_context() {
    let (database, project_id, chat_id) = seed_chat();
    let mut conn = database.write_connection().unwrap();
    let digest = "a".repeat(64);
    let first = start_session(
        &mut conn,
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("first-start").unwrap(),
            binding_id: BindingId::new("binding", "antigravity-acp").unwrap(),
            binding_digest: digest.clone(),
            harness_version: None,
            model_id: Some(ModelId::new("model", "gemini-4-neon").unwrap()),
            now_millis: 10,
        },
    )
    .unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let _activated = activate_session(
        &mut conn,
        ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: first.projection_revision,
            client_intent_id: ClientIntentId::parse("first-activate").unwrap(),
            session_id: first.session_id.clone(),
            runtime_epoch: epoch,
            artifact_digest: digest.clone(),
            now_millis: 11,
        },
    )
    .unwrap();
    let mut caps: CapabilitySnapshotV1 = serde_json::from_str(PENDING_CAPABILITIES_JSON).unwrap();
    caps.protocol_version = RequiredText::new("protocol", "1").unwrap();
    caps.prompt = true;
    let ready = complete_activation(
        &mut conn,
        CompleteActivationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: first.session_id.clone(),
            runtime_epoch: epoch,
            binding_digest: digest.clone(),
            artifact_digest: digest.clone(),
            external_session_id: ExternalId::new("ext", "agy-1").unwrap(),
            capabilities_json: serde_json::to_string(&caps).unwrap(),
            now_millis: 12,
        },
    )
    .unwrap();
    // Record a completed turn in the first session containing a secret that must be redacted.
    let prepared = prepare_turn(
        &mut conn,
        PrepareTurnCommand {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: chat_id.clone(),
            session_id: first.session_id.clone(),
            runtime_epoch: epoch,
            expected_projection_revision: ready.projection_revision,
            client_intent_id: ClientIntentId::parse("turn-1").unwrap(),
            prompt: Prompt::new(
                "prompt",
                "Please check api_key=sk-secret1234567890 in auth.ts",
            )
            .unwrap(),
            now_millis: 13,
        },
    )
    .unwrap();
    // Active turn refuses head replacement.
    let blocked = replace_session_head(
        &mut conn,
        ReplaceSessionHeadCommand {
            start: StartSessionCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision: prepared.projection_revision,
                client_intent_id: ClientIntentId::parse("blocked-switch").unwrap(),
                binding_id: BindingId::new("binding", "claude-code-sdk").unwrap(),
                binding_digest: digest.clone(),
                harness_version: None,
                model_id: Some(ModelId::new("model", "opus-5.5").unwrap()),
                now_millis: 14,
            },
            carry_context: true,
        },
    );
    assert!(matches!(
        blocked,
        Err(StoreError::Conflict {
            resource: "activeTurn"
        })
    ));

    // Complete turn and park epoch so head is idle.
    for next_state in ["sending", "running"] {
        conn.execute(
            "UPDATE turns SET state=?1,updated_at=14 WHERE id=?2",
            rusqlite::params![next_state, prepared.turn_id.as_str()],
        )
        .unwrap();
    }
    conn.execute(
        "UPDATE turns SET state='completed',terminal_at=15,updated_at=15 WHERE id=?1",
        [prepared.turn_id.as_str()],
    )
    .unwrap();
    conn.execute(
        "UPDATE session_runtime_epochs SET state='exited',terminal_at=15 WHERE session_id=?1",
        [first.session_id.as_str()],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET state='ready',residency='cold' WHERE id=?1",
        [first.session_id.as_str()],
    )
    .unwrap();

    let switched = replace_session_head(
        &mut conn,
        ReplaceSessionHeadCommand {
            start: StartSessionCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision: prepared.projection_revision,
                client_intent_id: ClientIntentId::parse("switch-to-claude").unwrap(),
                binding_id: BindingId::new("binding", "claude-code-sdk").unwrap(),
                binding_digest: digest.clone(),
                harness_version: None,
                model_id: Some(ModelId::new("model", "opus-5.5").unwrap()),
                now_millis: 16,
            },
            carry_context: true,
        },
    )
    .unwrap();
    assert_eq!(switched.disposition, MutationDisposition::Applied);
    assert_ne!(switched.session_id, first.session_id);

    let old_state: String = conn
        .query_row(
            "SELECT state FROM agent_sessions WHERE id=?1",
            [first.session_id.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old_state, "closed");

    // Turn 1 carries a redacted preamble while keeping the user's visible bubble clean.
    let user_prompt = Prompt::new("prompt", "Now refactor auth.ts cleanly").unwrap();
    let carried = attach_harness_switch_context(
        &conn,
        project_id.as_str(),
        chat_id.as_str(),
        switched.session_id.as_str(),
        user_prompt,
    );
    assert!(
        carried
            .as_str()
            .contains("Conversation context carried over")
    );
    assert!(carried.as_str().contains("auth.ts"));
    assert!(!carried.as_str().contains("sk-secret1234567890"));
    assert_eq!(carried.display_text(), "Now refactor auth.ts cleanly");
    assert_eq!(
        carried.user_payload()["text"],
        "Now refactor auth.ts cleanly"
    );

    // Leading slash commands stay verbatim.
    let slash = Prompt::new("prompt", "/compact").unwrap();
    let slash_out = attach_harness_switch_context(
        &conn,
        project_id.as_str(),
        chat_id.as_str(),
        switched.session_id.as_str(),
        slash,
    );
    assert_eq!(slash_out.as_str(), "/compact");
}
