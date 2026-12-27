use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{
        ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
    },
    intent::ExternalId,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    AcpChatPage, AdapterStoreOwner, TurnUndoneCommand, UndoneThread, hex_digest, load_chat_page,
    pending_thread_rewind, record_turn_undone,
};
use sage_db::{database::Database, rusqlite::params};

pub const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"pending","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":false,"cancel":false,"rewind":{"effects":{"conversation":false,"files":false},"targets":"latestTurn","forkAt":false,"onResume":false},"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;

const DIGEST: &str = "c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2";

pub struct Fixture {
    pub database: Database,
    pub project: SageProjectId,
    pub chat: SageChatId,
    pub root: sage_test_support::temp_dir::TestTempDir,
}

impl Fixture {
    pub fn new(binding: &str, capabilities: &str) -> Self {
        let root = sage_test_support::temp_dir::TestTempDir::new("sage-undo");
        let database = super::open_database(&root.join("sage.db")).unwrap();
        let seeded = super::create_project_with_chat(&database, root.path());
        let (project, chat) = (seeded.id, seeded.chat_id);
        database
            .connection()
            .execute_batch(&format!(
                "UPDATE chats SET projection_revision=1 WHERE id='{chat}';
                 INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
                   harness_version,model_id,external_session_id,capabilities_json,state,residency,
                   legacy,revision,projection_revision,created_at,updated_at,terminal_at)
                 VALUES('session-a','{project}','{chat}',0,'{binding}','{DIGEST}','2.1.319',
                   'opus','thread-a','{capabilities}','ready','cold',0,1,1,1,1,NULL);
                 INSERT INTO acp_session_usage VALUES('{project}','{chat}','session-a',1,0,0,0,0,0,0);
                 INSERT INTO chat_session_heads VALUES('{project}','{chat}','session-a',1,1);
                 INSERT INTO session_runtime_epochs VALUES('{project}','{chat}','session-a',1,
                   'exited',NULL,1,2,'userClose');",
            ))
            .unwrap();
        Self {
            root,
            database,
            project: SageProjectId::parse(project).unwrap(),
            chat: SageChatId::parse(chat).unwrap(),
        }
    }

    pub fn epoch(&self) -> i64 {
        self.database
            .connection()
            .query_row(
                "SELECT MAX(runtime_epoch) FROM session_runtime_epochs WHERE session_id='session-a'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub fn turn(&self, id: &str, ordinal: i64) {
        self.ended_turn(id, ordinal, "completed");
    }

    pub fn ended_turn(&self, id: &str, ordinal: i64, state: &str) {
        let epoch = self.epoch();
        self.database
            .connection()
            .execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
                   client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,'session-a',?6,?4,?1,?7,'correlated',0,?5,?5,?5)",
                params![
                    id,
                    self.project.as_str(),
                    self.chat.as_str(),
                    ordinal,
                    10 + ordinal,
                    epoch,
                    state
                ],
            )
            .unwrap();
    }

    pub fn run(&self) {
        let epoch = self.epoch() + 1;
        self.database
            .connection()
            .execute_batch(&format!(
                "UPDATE agent_sessions SET residency='hot' WHERE id='session-a';
                 INSERT INTO session_runtime_epochs
                   VALUES('{}','{}','session-a',{epoch},'running',NULL,3,NULL,NULL);",
                self.project.as_str(),
                self.chat.as_str(),
            ))
            .unwrap();
    }

    pub fn undo_reverted(&self, turn: &str) {
        let owner = self.owner();
        let command = TurnUndoneCommand {
            rewind_turns: Vec::new(),
            owner,
            turn_id: SageTurnId::parse(turn).unwrap(),
            harness_reverted: true,
            cut_at: None,
            now_millis: 50,
        };
        record_turn_undone(&self.database, &command).unwrap();
    }

    pub fn owner(&self) -> RuntimeOwner {
        RuntimeOwner {
            project_id: self.project.clone(),
            chat_id: self.chat.clone(),
            session_id: SageAgentSessionId::parse("session-a").unwrap(),
            runtime_epoch: RuntimeEpoch::new(self.epoch() as u64).unwrap(),
        }
    }

    pub fn store_owner(&self, turn_id: &SageTurnId) -> AdapterStoreOwner {
        let owner = self.owner();
        AdapterStoreOwner {
            owner,
            turn_id: turn_id.clone(),
            binding_digest: DIGEST.into(),
            external_session_id: ExternalId::new("externalSessionId", "thread-a").unwrap(),
        }
    }

    pub fn user_prompt(&self, turn: &str, prompt: &Prompt) {
        let payload =
            serde_json::json!({"kind":"text","payload":prompt.user_payload()}).to_string();
        self.text(turn, 0, "completed", &payload);
    }

    pub fn answer(&self, turn: &str, ordinal: i64, lifecycle: &str, text: &str) {
        let payload = serde_json::json!({"kind":"text","payload":{"text":text}});
        self.text(turn, ordinal, lifecycle, &payload.to_string());
    }

    fn text(&self, turn: &str, ordinal: i64, lifecycle: &str, payload: &str) {
        let epoch = self.epoch();
        self.database
            .connection()
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,
                   created_at,updated_at,terminal_at)
                 VALUES(?1||'-'||?8,?2,?3,'session-a',?1,?4,?8,'primary','text',?9,?5,?6,?7,0,1,1,1)",
                params![
                    turn,
                    self.project.as_str(),
                    self.chat.as_str(),
                    epoch,
                    payload,
                    payload.len() as i64,
                    hex_digest(payload.as_bytes()),
                    ordinal,
                    lifecycle
                ],
            )
            .unwrap();
    }

    fn page(&self) -> AcpChatPage {
        load_chat_page(
            &self.database.connection(),
            self.project.clone(),
            self.chat.clone(),
            None,
        )
        .unwrap()
    }

    pub fn page_turns(&self) -> Vec<String> {
        let page = self.page();
        let turns = page.turns.as_slice().iter();
        turns.map(|turn| turn.id.as_str().to_owned()).collect()
    }

    pub fn revision(&self) -> ProjectionRevision {
        self.page().projection_revision
    }

    pub fn pending(&self) -> Option<(String, UndoneThread)> {
        pending_thread_rewind(&self.database.connection(), "session-a")
            .unwrap()
            .map(|rewind| (rewind.turn_id.as_str().to_owned(), rewind.thread))
    }
}
