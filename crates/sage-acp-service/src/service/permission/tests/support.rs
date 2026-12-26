use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use sage_acp_core::AdapterCommand;
use sage_acp_protocol::{
    contract::{
        BoundedVec, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId,
        SageServerRequestId, SageTurnId,
    },
    intent::{NormalizedPayload, PermissionOptionKind, ToolCategory},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{
    HostCancelIntent, HostCloseIntent, HostError, HostPromptIntent, PromptWrite, RuntimeEngine,
    RuntimeHost,
};
use sage_acp_store::{AdapterTurnCursor, SendObservation};

use super::super::AcpService;

struct Port {
    owner: RuntimeOwner,
    database: sage_db::database::Database,
    commands: Arc<Mutex<Vec<AdapterCommand>>>,
}

impl RuntimeEngine for Port {
    fn activate(&mut self, owner: &RuntimeOwner) -> Result<(), HostError> {
        (owner == &self.owner)
            .then_some(())
            .ok_or(HostError::Intent)
    }

    fn resolve_permission(
        &mut self,
        owner: &RuntimeOwner,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<(), HostError> {
        if owner != &self.owner || request_id.as_str() == "request-refused" {
            return Err(HostError::Intent);
        }
        if decision == PermissionDecision::Ask {
            return Ok(());
        }
        let state: String = self
            .database
            .connection()
            .query_row(
                "SELECT state FROM server_requests WHERE id=?1",
                [request_id.as_str()],
                |row| row.get(0),
            )
            .map_err(|_| HostError::Intent)?;
        let expected = match decision {
            PermissionDecision::Deny(_) => "declinePending",
            _ => "allowPending",
        };
        if state != expected {
            return Err(HostError::State);
        }
        self.commands
            .lock()
            .unwrap()
            .push(AdapterCommand::ResolvePermission {
                request_id: request_id.clone(),
                decision,
            });
        Ok(())
    }

    fn prepare_prompt(&mut self, _: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        Err(HostError::State)
    }

    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        Err(HostError::State)
    }

    fn observe_send(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
        _: SendObservation,
    ) -> Result<(), HostError> {
        Err(HostError::State)
    }

    fn begin_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }

    fn dispatch_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }

    fn accept_terminal(&mut self, _: &AdapterTurnCursor) -> Result<(), HostError> {
        Err(HostError::State)
    }

    fn begin_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }

    fn converge_zero(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }

    fn finalize_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }

    fn shutdown(&mut self, _: Instant) -> Result<(), HostError> {
        Ok(())
    }
}

pub(crate) fn service_with_pending_requests(
    commands: Arc<Mutex<Vec<AdapterCommand>>>,
) -> (AcpService, RuntimeOwner) {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let project =
        crate::test_support::create_project_with_chat(&database, &std::env::current_dir().unwrap());
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse(project.id).unwrap(),
        chat_id: SageChatId::parse(project.chat_id).unwrap(),
        session_id: SageAgentSessionId::parse("session-permission").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let service = AcpService::new(database.clone()).unwrap();
    let ids = [
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
    ];
    let connection = database.connection();
    for statement in [
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           capabilities_json,state,residency,created_at,updated_at)
         VALUES(?3,?1,?2,1,'binding',printf('%064d',0),'{}','active','hot',1,1)",
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
           started_at) VALUES(?1,?2,?3,1,'running',1)",
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,created_at,updated_at)
         VALUES('turn-permission',?1,?2,?3,1,0,'intent-permission','running','completeBytes',1,1)",
        "INSERT INTO acp_session_usage VALUES(?1,?2,?3,0,0,0,0,0,0,0)",
    ] {
        connection.execute(statement, ids).unwrap();
    }
    drop(connection);
    for (request_id, external_request_id, offered) in [
        (
            "scoped-deny",
            "request-deny",
            PermissionOptionKind::RejectOnce,
        ),
        (
            "request-allow",
            "request-allow",
            PermissionOptionKind::AllowOnce,
        ),
        (
            "request-ask",
            "request-ask",
            PermissionOptionKind::RejectOnce,
        ),
        (
            "request-refused",
            "request-refused",
            PermissionOptionKind::RejectOnce,
        ),
        (
            "request-question",
            "request-question",
            PermissionOptionKind::RejectOnce,
        ),
    ] {
        let user_input = (request_id == "request-question").then(|| {
            Box::new(
                serde_json::from_value(serde_json::json!({"questions": [
                    {"id": "framework", "header": "Tests", "question": "Which framework?",
                     "options": [{"label": "Vitest", "description": ""}]},
                    {"id": "token", "header": "Token", "question": "API token?", "secret": true}
                ]}))
                .unwrap(),
            )
        });
        let payload = NormalizedPayload::PermissionRequest {
            user_input,
            category: ToolCategory::Other,
            summary: SafeText::new("summary", "Permission").unwrap(),
            always_allow_scopes: Default::default(),
            accepts_deny_reason: request_id == "request-ask",
            offered_option_kinds: Some(BoundedVec::new("offered", vec![offered]).unwrap()),
            reason: None,
            is_plan_approval: false,
        };
        insert_permission_request(&database, &owner, request_id, external_request_id, &payload);
    }
    let host = Arc::new(
        RuntimeHost::start(Port {
            owner: owner.clone(),
            database,
            commands,
        })
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    (service, owner)
}

fn insert_permission_request(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
    request_id: &str,
    external_request_id: &str,
    payload: &NormalizedPayload,
) {
    let digest = "0".repeat(64);
    database
        .connection()
        .execute(
            "INSERT INTO server_requests(
               id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,
               external_request_id,kind,payload_digest_version,payload_digest,state,
               normalized_payload_json,revision,created_at,updated_at,resolved_at
             ) VALUES(?1,?2,?3,?4,'turn-permission',1,?5,?7,'permission',1,?5,
                      'received',?6,0,1,1,NULL)",
            rusqlite::params![
                request_id,
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                &digest,
                serde_json::to_string(payload).unwrap(),
                external_request_id,
            ],
        )
        .unwrap();
}

pub(super) fn permission_snapshot(
    service: &AcpService,
    request_id: &str,
) -> (String, i64, i64, i64) {
    let connection = service.database.connection();
    let (state, revision) = connection
        .query_row(
            "SELECT state,revision FROM server_requests WHERE id=?1",
            [request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let projection_revision = connection
        .query_row(
            "SELECT projection_revision FROM agent_sessions WHERE id='session-permission'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let fact_count = connection
        .query_row("SELECT COUNT(*) FROM session_facts", [], |row| row.get(0))
        .unwrap();
    (state, revision, projection_revision, fact_count)
}
