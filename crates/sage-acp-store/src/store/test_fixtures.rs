use std::sync::{LazyLock, Mutex, PoisonError};

use rusqlite::Connection;
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SafeText, SageAgentSessionId, SageChatId, SageProjectId,
    },
    intent::{BindingId, ExternalId, ModelId, NormalizedPayload},
    lifecycle::ItemLifecycle,
    scheduler::RuntimeOwner,
};

use super::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, ItemIngressCommand,
    PrepareTurnCommand, StartSessionCommand, TurnMutationCommand, commands::prepare_turn, facts,
    send::begin_send,
};

/// An empty chat in a database with the shipped schema.
pub fn setup() -> Connection {
    static MIGRATED: LazyLock<Mutex<Connection>> = LazyLock::new(|| {
        let path = std::path::Path::new(":memory:");
        let (connection, _) = crate::migration::open_or_migrate(path)
            .unwrap()
            .into_parts();
        Mutex::new(connection)
    });
    let mut connection = Connection::open_in_memory().unwrap();
    let migrated = MIGRATED.lock().unwrap_or_else(PoisonError::into_inner);
    rusqlite::backup::Backup::new(&migrated, &mut connection)
        .unwrap()
        .run_to_completion(1024, std::time::Duration::ZERO, None)
        .unwrap();
    connection
        .execute_batch(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at)
             VALUES('project-one','Project',0,0,0);
             INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
             VALUES('root-one','project-one','C:/project','c:/project',0);
             INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             VALUES('chat-one','project-one',0,'Chat: Fixture',0,0);
             INSERT INTO acp_project_usage VALUES('project-one',1,0,0,0,0,0,0);
             UPDATE acp_store_usage SET chat_count=1;",
        )
        .unwrap();
    connection
}

/// The chat of [`setup`] with a ready session whose runtime is running.
pub fn live_session() -> Connection {
    let connection = setup();
    connection
        .execute_batch(&format!(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
             VALUES('session-one','project-one','chat-one',0,'binding','{binding}','adapter-session','{capabilities}','ready','hot',0,0);
             INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
             VALUES('project-one','chat-one','session-one',0,0);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
             VALUES('project-one','chat-one','session-one',1,'running','{artifact}',0);
             INSERT INTO acp_session_usage VALUES('project-one','chat-one','session-one',0,0,0,0,0,0,0);
             UPDATE acp_project_usage SET session_count=1;
             UPDATE acp_store_usage SET session_count=1;",
            binding = "a".repeat(64),
            capabilities = capabilities(),
            artifact = "d".repeat(64),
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

/// A turn of [`live_session`] whose prompt is being sent.
pub fn fixture() -> Fixture {
    let mut connection = live_session();
    let session_id = SageAgentSessionId::parse("session-one").unwrap();
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let prepared = prepare_turn(
        &mut connection,
        PrepareTurnCommand {
            owner: RuntimeOwner {
                project_id: project(),
                chat_id: chat(),
                session_id: session_id.clone(),
                runtime_epoch,
            },
            project_generation: ProjectGeneration::new(1).unwrap(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("adapter-turn").unwrap(),
            prompt: Prompt::new("prompt", "test").unwrap(),
            now_millis: 4,
        },
    )
    .unwrap();
    let owner = AdapterStoreOwner {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id,
            runtime_epoch,
        },
        turn_id: prepared.turn_id,
        binding_digest: "a".repeat(64),
        external_session_id: ExternalId::new("external", "adapter-session").unwrap(),
    };
    let sending = TurnMutationCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: owner.owner.session_id.clone(),
            runtime_epoch,
        },
        turn_id: owner.turn_id.clone(),
        expected_revision: prepared.turn_revision,
        now_millis: 5,
    };
    begin_send(&mut connection, sending).unwrap();
    Fixture { connection, owner }
}

pub fn text(body: impl Into<String>) -> NormalizedPayload {
    NormalizedPayload::Text {
        text: SafeText::new("text", body).unwrap(),
        phase: None,
    }
}

pub fn item(
    owner: &AdapterStoreOwner,
    external: &str,
    payload: NormalizedPayload,
    lifecycle: ItemLifecycle,
) -> ItemIngressCommand {
    let json = serde_json::to_string(&payload).unwrap();
    ItemIngressCommand {
        encoded_payload: None,
        owner: owner.owner.clone(),
        turn_id: owner.turn_id.clone(),
        external_item_id: ExternalId::new("external", external).unwrap(),
        activity_id: None,
        payload,
        payload_digest: facts::hex_digest(json.as_bytes()),
        lifecycle,
        tool_state: None,
        now_millis: 6,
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
