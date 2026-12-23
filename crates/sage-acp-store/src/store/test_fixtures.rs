use rusqlite::Connection;
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
    },
    intent::{BindingId, ExternalId, ModelId},
};

mod scenarios;

pub use scenarios::*;

use super::{
    ActivateSessionCommand, AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner,
    CompleteActivationCommand, PrepareTurnCommand, StartSessionCommand, TurnMutationCommand,
    activate_session, commands::prepare_turn, complete_activation, send::begin_send, start_session,
};

pub fn setup() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE project_roots(id TEXT PRIMARY KEY,project_id TEXT,absolute_path TEXT,canonical_key TEXT,ordinal INTEGER);
         CREATE TABLE chats(id TEXT PRIMARY KEY,project_id TEXT,ordinal INTEGER,title TEXT,projection_revision INTEGER,created_at INTEGER,updated_at INTEGER);
         CREATE TABLE chat_lineage(child_project_id TEXT,child_chat_id TEXT PRIMARY KEY,parent_project_id TEXT,parent_chat_id TEXT,source_turn_id TEXT,relation TEXT);
         CREATE TABLE acp_child_thread_transcripts(native_child_thread_id TEXT PRIMARY KEY,project_id TEXT,chat_id TEXT,updated_at INTEGER);
         CREATE TABLE acp_imported_histories(session_id TEXT PRIMARY KEY,history_json TEXT,created_at INTEGER);
         CREATE TABLE agent_sessions(id TEXT PRIMARY KEY,project_id TEXT,chat_id TEXT,ordinal INTEGER,binding_id TEXT,binding_digest TEXT,harness_version TEXT,model_id TEXT,external_session_id TEXT,capabilities_json TEXT,state TEXT,residency TEXT,legacy INTEGER,revision INTEGER,projection_revision INTEGER,created_at INTEGER,updated_at INTEGER,terminal_at INTEGER);
         CREATE TABLE chat_session_heads(project_id TEXT,chat_id TEXT PRIMARY KEY,session_id TEXT UNIQUE,installed_revision INTEGER,installed_at INTEGER);
         CREATE TABLE session_runtime_epochs(project_id TEXT,chat_id TEXT,session_id TEXT,runtime_epoch INTEGER,state TEXT,artifact_digest TEXT,started_at INTEGER,terminal_at INTEGER,exit_kind TEXT,PRIMARY KEY(session_id,runtime_epoch));
         CREATE TABLE turns(id TEXT PRIMARY KEY,project_id TEXT,chat_id TEXT,session_id TEXT,runtime_epoch INTEGER,ordinal INTEGER,client_intent_id TEXT,state TEXT,delivery_state TEXT,revision INTEGER,created_at INTEGER,updated_at INTEGER,terminal_at INTEGER);
         CREATE TABLE items(id TEXT PRIMARY KEY,project_id TEXT,chat_id TEXT,session_id TEXT,turn_id TEXT,runtime_epoch INTEGER,ordinal INTEGER,origin TEXT,activity_id TEXT,kind TEXT,lifecycle TEXT,tool_state TEXT,external_item_id TEXT,payload_json TEXT,payload_bytes INTEGER,payload_digest TEXT,revision INTEGER,created_at INTEGER,updated_at INTEGER,terminal_at INTEGER);
         CREATE TABLE session_activities(id TEXT,project_id TEXT,chat_id TEXT,session_id TEXT,turn_id TEXT,runtime_epoch INTEGER,external_activity_id TEXT,activity_kind TEXT,parent_activity_id TEXT,parent_item_id TEXT,role TEXT,lifecycle TEXT,depth INTEGER,observed_sequence INTEGER,provenance_json TEXT,revision INTEGER,created_at INTEGER,updated_at INTEGER,terminal_at INTEGER);
         CREATE TABLE server_requests(id TEXT PRIMARY KEY,project_id TEXT,chat_id TEXT,session_id TEXT,turn_id TEXT,runtime_epoch INTEGER,binding_digest TEXT,external_request_id TEXT,kind TEXT,payload_digest_version INTEGER,payload_digest TEXT,state TEXT,normalized_payload_json TEXT,revision INTEGER,created_at INTEGER,updated_at INTEGER,resolved_at INTEGER);
         CREATE TABLE session_facts(project_id TEXT,chat_id TEXT,session_id TEXT,sequence INTEGER,turn_id TEXT,kind TEXT,payload_json TEXT,payload_bytes INTEGER,payload_digest TEXT,projection_revision INTEGER,created_at INTEGER,PRIMARY KEY(session_id,sequence));
         CREATE TABLE acp_session_usage(project_id TEXT,chat_id TEXT,session_id TEXT PRIMARY KEY,turn_count INTEGER,item_count INTEGER,item_bytes INTEGER,fact_count INTEGER,fact_bytes INTEGER,payload_bytes INTEGER,revision INTEGER);
         CREATE TABLE acp_project_usage(project_id TEXT PRIMARY KEY,chat_count INTEGER,session_count INTEGER,turn_count INTEGER,item_count INTEGER,fact_count INTEGER,payload_bytes INTEGER,revision INTEGER);
         CREATE TABLE acp_store_usage(singleton INTEGER PRIMARY KEY,chat_count INTEGER,session_count INTEGER,turn_count INTEGER,item_count INTEGER,item_bytes INTEGER,fact_count INTEGER,fact_bytes INTEGER,shared_payload_bytes INTEGER,revision INTEGER);
         INSERT INTO project_roots VALUES('root-one','project-one','C:/project','c:/project',0);
         INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-one','project-one',0,'Chat',0,0,0);
         INSERT INTO acp_project_usage VALUES('project-one',1,0,0,0,0,0,0);
         INSERT INTO acp_store_usage VALUES(1,1,0,0,0,0,0,0,0,0);",
    ).unwrap();
    connection
        .execute_batch(
            "CREATE UNIQUE INDEX snapshot_fixture_item_owner
         ON items(project_id,chat_id,session_id,turn_id,id,runtime_epoch);",
        )
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../../migrations/010_acp_file_change_snapshots.sql"
        ))
        .unwrap();
    connection
        .execute_batch(
            "CREATE UNIQUE INDEX fixture_session_owner ON agent_sessions(project_id,chat_id,id);",
        )
        .unwrap();
    connection
        .execute_batch(include_str!("../../migrations/021_acp_session_scope.sql"))
        .unwrap();
    connection
        .execute_batch(
            "CREATE TABLE acp_turn_usage_snapshots(project_id TEXT,chat_id TEXT,session_id TEXT,turn_id TEXT,runtime_epoch INTEGER,input_tokens INTEGER,output_tokens INTEGER,context_window INTEGER,revision INTEGER,created_at INTEGER,updated_at INTEGER,PRIMARY KEY(session_id,runtime_epoch,turn_id));",
        )
        .unwrap();
    connection
        .execute_batch(
            "CREATE TABLE acp_turn_terminal_reasons(project_id TEXT,chat_id TEXT,session_id TEXT,turn_id TEXT,runtime_epoch INTEGER,kind TEXT,message TEXT,remediation TEXT,resets_at_ms INTEGER,created_at INTEGER,PRIMARY KEY(session_id,runtime_epoch,turn_id));",
        )
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../../migrations/019_turn_workspace_changes.sql"
        ))
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../../migrations/020_chat_title_provenance.sql"
        ))
        .unwrap();
    connection
        .execute_batch(include_str!("../../migrations/024_session_resume_link.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!("../../migrations/025_chat_title_source.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../../migrations/026_session_facts_turn_index.sql"
        ))
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../../migrations/027_browser_operation_terminal_index.sql"
        ))
        .unwrap();
    connection
}

impl StartSessionCommand {
    pub fn for_test(project_id: SageProjectId, chat_id: SageChatId, binding_id: &str) -> Self {
        Self {
            project_id,
            chat_id,
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", binding_id).expect("test binding id"),
            binding_digest: "a".repeat(64),
            harness_version: None,
            model_id: None,
            now_millis: 1,
        }
    }

    pub fn revision(mut self, revision: ProjectionRevision) -> Self {
        self.expected_projection_revision = revision;
        self
    }

    pub fn intent(mut self, client_intent_id: ClientIntentId) -> Self {
        self.client_intent_id = client_intent_id;
        self
    }

    pub fn intent_str(mut self, client_intent_id: &str) -> Self {
        self.client_intent_id =
            ClientIntentId::parse(client_intent_id).expect("test client intent id");
        self
    }

    pub fn digest(mut self, binding_digest: impl Into<String>) -> Self {
        self.binding_digest = binding_digest.into();
        self
    }

    pub fn harness_version(mut self, version: &str) -> Self {
        self.harness_version = Some(
            sage_acp_protocol::contract::SafeText::new("version", version)
                .expect("test harness version"),
        );
        self
    }

    pub fn model(mut self, model: &str) -> Self {
        self.model_id = Some(ModelId::new("model", model).expect("test model id"));
        self
    }

    pub fn model_id(mut self, model_id: Option<ModelId>) -> Self {
        self.model_id = model_id;
        self
    }

    pub fn now(mut self, now_millis: i64) -> Self {
        self.now_millis = now_millis;
        self
    }
}

pub fn capabilities() -> String {
    sage_acp_core::test_support::capabilities_json_with(|capabilities| {
        capabilities.protocol_version = RequiredText::new("protocol", "fixture-v1").unwrap();
        capabilities.model_count = 1;
    })
}

pub fn start(expected: u64, intent: &str) -> StartSessionCommand {
    StartSessionCommand::for_test(project(), chat(), "fixture")
        .revision(ProjectionRevision::new(expected).unwrap())
        .intent_str(intent)
        .harness_version("1.0.0")
        .model("fixture-model")
        .now(10)
}

pub struct Fixture {
    pub connection: rusqlite::Connection,
    pub owner: AdapterStoreOwner,
}

pub fn fixture() -> Fixture {
    let mut connection = setup();
    let started = start_session(&mut connection, start(0, "adapter-start")).unwrap();
    activate_session(
        &mut connection,
        ActivateSessionCommand {
            project_id: project(),
            chat_id: chat(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::parse("adapter-activate").unwrap(),
            session_id: started.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            artifact_digest: "d".repeat(64),
            now_millis: 2,
        },
    )
    .unwrap();
    let external_session_id = ExternalId::new("external", "adapter-session").unwrap();
    complete_activation(
        &mut connection,
        CompleteActivationCommand {
            project_id: project(),
            chat_id: chat(),
            session_id: started.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            binding_digest: "a".repeat(64),
            artifact_digest: "d".repeat(64),
            external_session_id: external_session_id.clone(),
            capabilities_json: capabilities(),
            now_millis: 3,
        },
    )
    .unwrap();
    let prepared = prepare_turn(
        &mut connection,
        PrepareTurnCommand {
            project_id: project(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: chat(),
            session_id: started.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            expected_projection_revision: ProjectionRevision::new(3).unwrap(),
            client_intent_id: ClientIntentId::parse("adapter-turn").unwrap(),
            prompt: Prompt::new("prompt", "test").unwrap(),
            now_millis: 4,
        },
    )
    .unwrap();
    begin_send(
        &mut connection,
        TurnMutationCommand {
            project_id: project(),
            chat_id: chat(),
            session_id: started.session_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            turn_id: prepared.turn_id.clone(),
            expected_revision: prepared.turn_revision,
            now_millis: 5,
        },
    )
    .unwrap();
    Fixture {
        connection,
        owner: AdapterStoreOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: started.session_id,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            turn_id: prepared.turn_id,
            binding_digest: "a".repeat(64),
            external_session_id,
        },
    }
}

pub fn migrated_fixture() -> Fixture {
    let (connection, _) = crate::migration::open_or_migrate(std::path::Path::new(":memory:"))
        .unwrap()
        .into_parts();
    connection.execute_batch(&format!(
        "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-one','Project',1,1,1);
         INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal) VALUES('root-one','project-one','C:/project','c:/project',0);
         INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-one','project-one',0,'Chat',0,1,1);
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at) VALUES('session-one','project-one','chat-one',0,'binding','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','adapter-session','{}','active','hot',0,0,0,1,1);
         INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES('project-one','chat-one','session-one',0,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('project-one','chat-one','session-one',1,'running','dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',1);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at) VALUES('turn-one','project-one','chat-one','session-one',1,0,'intent-one','running','correlated',0,1,1);
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at) VALUES('item-one','project-one','chat-one','session-one','turn-one',1,0,'primary',NULL,'text','completed',NULL,'item-one','{{\"kind\":\"text\",\"payload\":{{\"text\":\"prompt\"}}}}',43,'b2bf66ef982a206f5552f31203f5825ec8155829efc5a4d0f63ba817a6dbe9fe',0,1,1,1);",
        capabilities(),
    )).unwrap();
    connection.execute_batch(
        "INSERT INTO acp_project_usage(project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision)
         VALUES('project-one',1,1,1,1,0,43,0);
         INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES('project-one','chat-one','session-one',1,1,43,0,0,43,0);
         UPDATE acp_store_usage SET chat_count=1,session_count=1,turn_count=1,item_count=1,
           item_bytes=43,shared_payload_bytes=43 WHERE singleton=1;",
    ).unwrap();
    Fixture {
        connection,
        owner: AdapterStoreOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: SageAgentSessionId::parse("session-one").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            turn_id: SageTurnId::parse("turn-one").unwrap(),
            binding_digest: "a".repeat(64),
            external_session_id: ExternalId::new("external", "adapter-session").unwrap(),
        },
    }
}

pub fn batch(
    owner: &AdapterStoreOwner,
    events: Vec<AdapterInboundEvent>,
) -> AdapterInboundBatchCommand {
    AdapterInboundBatchCommand::new(owner.clone(), 1024, 4096, events).unwrap()
}

pub fn project() -> SageProjectId {
    SageProjectId::parse("project-one").unwrap()
}

pub fn chat() -> SageChatId {
    SageChatId::parse("chat-one").unwrap()
}
