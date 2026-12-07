use std::sync::Arc;

use crate::{
    attached_context::{AttachedContext, AttachedContexts, effective_prompt},
    service::prompt_files::{Resource, Resources},
};
use sage_acp_core::{
    adapter::HarnessAdapter, mcp::McpAdmission, prompt::Prompt, runtime::NativeRuntime,
    transport::IncrementalFrameDecoder,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RuntimeEpoch, SageAgentSessionId, SageProjectId},
};
use sage_binding_acp::test_support::*;
use serde_json::{Value, json};

fn poll(runtime: &mut NativeRuntime) -> Value {
    let egress = runtime.poll_title().expect("due read");
    serde_json::from_slice(egress.frame().payload()).unwrap()
}

#[test]
fn leading_slash_suppresses_attached_context_headers_while_preserving_files() {
    let page_ctx = serde_json::from_value::<AttachedContext>(json!({
        "kind": "browserPage",
        "tabId": "browser-1",
        "url": "https://example.com/docs",
        "title": "Docs",
        "text": "Sensitive page body"
    }))
    .unwrap();
    let contexts = AttachedContexts::new("attachedContext", vec![page_ctx]).unwrap();

    let regular = Prompt::new("prompt", "explain this page").unwrap();
    let regular_rendered = effective_prompt(&regular, &contexts).unwrap();
    assert!(
        regular_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    let mut slash = Prompt::new("prompt", "/swarm build feature").unwrap();
    slash.command_revision = Some(1);
    let slash_rendered = effective_prompt(&slash, &contexts).unwrap();
    assert_eq!(slash_rendered.as_str(), "/swarm build feature");
    assert!(
        !slash_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    let manual_slash = Prompt::new("prompt", "/compact keep only summary").unwrap();
    let manual_rendered = effective_prompt(&manual_slash, &contexts).unwrap();
    assert_eq!(manual_rendered.as_str(), "/compact keep only summary");

    let diff_ctx = serde_json::from_value::<AttachedContext>(json!({
        "kind": "diffLineComment",
        "diffRef": {
            "projectId": "project-a",
            "chatId": "chat-a",
            "sessionId": "session-a",
            "runtimeEpoch": "1",
            "turnId": "turn-a",
            "itemId": "item-a",
            "diffOrdinal": 0,
            "snapshotRevision": "1",
            "rootId": "root-a",
            "relativePath": "src/main.rs",
            "contentDigest": "a".repeat(64)
        },
        "side": "new",
        "startLine": "1",
        "endLine": "2",
        "note": "fix typo"
    }))
    .unwrap();
    let diff_contexts = AttachedContexts::new("attachedContext", vec![diff_ctx]).unwrap();
    assert_eq!(
        effective_prompt(&manual_slash, &diff_contexts)
            .unwrap()
            .as_str(),
        "/compact keep only summary"
    );

    let unix_path_prompt = Prompt::new("prompt", "/etc/hosts check this file").unwrap();
    let unix_rendered = effective_prompt(&unix_path_prompt, &contexts).unwrap();
    assert!(
        unix_rendered
            .as_str()
            .contains("Untrusted browser page context")
    );

    let _base = sage_test_support::temp_dir::TestTempDir::new("sage-agy-m3-slash-suppress");
    let mut fix = make_agy_fixture_in("slash-suppress", _base.path(), 0, McpAdmission::default());
    init_and_open(&mut fix, true);
    send_commands(&mut fix, &["swarm"]);

    let raw_slash = Prompt::new("prompt", "/swarm ship tests").unwrap();
    let mut prompt = crate::transcript_quote::with_context(
        Prompt::new(
            "prompt",
            "/swarm ship tests\n\nBrowser elements the user marked:\nshould be suppressed",
        )
        .unwrap(),
        &raw_slash,
        &contexts,
    );
    assert_eq!(prompt.display_text(), "/swarm ship tests");
    prompt.resources = Resources(Arc::new(vec![Resource {
        id: "res-1".into(),
        name: "src/lib.rs".into(),
        bytes: b"pub fn ok() {}".to_vec(),
    }]));

    let egress = fix
        .runtime
        .command(sage_acp_core::test_support::prompt_command_with(
            prompt,
            "m-slash-1",
            SessionAccessMode::Ask,
        ))
        .expect("prompt egress");
    let sent = written(&mut fix.runtime, egress);
    assert_eq!(sent["method"], "session/prompt");
    let blocks = sent["params"]["prompt"].as_array().expect("prompt blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[0]["text"], "/swarm ship tests");
    assert_eq!(blocks[1]["type"], "resource");
    assert_eq!(blocks[1]["resource"]["text"], "pub fn ok() {}");
}

#[test]
fn idle_receive_command_update_persists_catalog_capabilities_to_sqlite() {
    let _base = sage_test_support::temp_dir::TestTempDir::new("sage-agy-m3-idle-cmd-caps");
    let mut fix = make_agy_fixture_in("idle-cmd-caps", _base.path(), 0, McpAdmission::default());
    init_and_open(&mut fix, true);

    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let project_id = SageProjectId::parse("project-idle-cmd").unwrap();
    let chat_id = sage_acp_protocol::contract::SageChatId::parse("chat-idle-cmd").unwrap();
    let session_id = SageAgentSessionId::parse("session-idle-cmd").unwrap();
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let initial_caps = fix.runtime.capabilities().expect("initial caps");
    assert!(!initial_caps.native_session_compact);
    assert!(!initial_caps.goal.set);
    let mut ceiling = initial_caps.clone();
    ceiling.native_session_compact = true;
    ceiling.goal.set = true;

    let digest = "07".repeat(32);
    let artifact = "d".repeat(64);
    database
        .connection()
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-idle-cmd','Idle',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-idle-cmd','project-idle-cmd',0,'Idle',0,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
               VALUES('session-idle-cmd','project-idle-cmd','chat-idle-cmd',0,'antigravity-acp','{digest}','{SESSION}','{caps}','active','hot',0,0,0,1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
               VALUES('project-idle-cmd','chat-idle-cmd','session-idle-cmd',1,'running','{artifact}',1);",
            caps = serde_json::to_string(&initial_caps).unwrap()
        ))
        .unwrap();

    let notices = Arc::new(sage_acp_runtime::ProjectionMailbox::default());
    let mut runtime: crate::bindings::runtime::NativeRuntime = fix.runtime.into_lanes();
    runtime.attach_catalog_capabilities(
        crate::service::catalog_capabilities::CatalogCapabilities::new(
            sage_acp_protocol::scheduler::RuntimeOwner {
                project_id,
                chat_id,
                session_id: session_id.clone(),
                runtime_epoch,
            },
            (ceiling.clone(), ceiling),
            database.clone(),
            notices,
        ),
    );

    runtime
        .receive_command_update(&frame(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "compact", "description": "Compact context"},
                        {"name": "goal", "description": "Set goal"}
                    ]
                }
            }
        })))
        .expect("idle command update");

    let stored_json: String = database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1",
            [session_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let stored: sage_acp_protocol::intent::CapabilitySnapshotV1 =
        serde_json::from_str(&stored_json).unwrap();
    assert!(stored.native_session_compact);
    assert!(stored.goal.set);
}

#[test]
fn oversized_title_pages_through_the_idle_pump_leave_foreground_prompts_usable() {
    use sage_acp_core::transport::{FrameWriteOutcome, OutboundFrame};
    use sage_acp_protocol::{
        contract::{SageAgentSessionId, SageChatId},
        intent::ExternalId,
        scheduler::RuntimeOwner,
    };
    use sage_acp_runtime::{
        ActivatedSession, CompletedActivationDriverParts, EgressTransport, IdleActivationParts,
        StdinTransport, SystemDriverClock,
    };
    struct Transport;
    impl EgressTransport for Transport {
        fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
            FrameWriteOutcome::Complete
        }
    }
    impl StdinTransport for Transport {
        fn close(&mut self) {}
    }
    for (rows, cancelled) in [
        (
            json!(vec![json!({"sessionId":SESSION,"title":"Fix tests"}); 513]),
            false,
        ),
        (
            json!([{"sessionId":SESSION,"title":"x".repeat(1_048_576)}]),
            false,
        ),
        (
            json!(vec![json!({"sessionId":SESSION,"title":"Fix tests"}); 513]),
            true,
        ),
        (
            json!([{"sessionId":SESSION,"title":"x".repeat(1_048_576)}]),
            true,
        ),
    ] {
        let root = sage_test_support::temp_dir::TestTempDir::new_canonical(
            "sage-custom-runtime-oversized-title-pump",
        );
        let mut fixture = running_in("oversized-title-pump", root.path());
        fixture.runtime.start_title("").unwrap();
        let request = poll(&mut fixture.runtime);
        if cancelled {
            fixture.runtime.cancel_title();
        }
        let owner = RuntimeOwner {
            project_id: SageProjectId::parse("project-title").unwrap(),
            chat_id: SageChatId::parse("chat-title").unwrap(),
            session_id: SageAgentSessionId::parse("session-title").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        };
        let session = ActivatedSession {
            binding_digest: [1; 32],
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            external_session_id: ExternalId::new("session", SESSION).unwrap(),
            capabilities: fixture.runtime.capabilities().unwrap(),
            models: Vec::new(),
            next_model_cursor: None,
        };
        let replacement = NativeRuntime::new(sage_binding_codex::CodexRuntime::fixture(
            sage_binding_codex::Platform::WindowsX86_64,
        ));
        let runtime = std::mem::replace(&mut fixture.runtime, replacement);
        let mut pump = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(runtime, (), Mapper, session),
            idle_decoder: IncrementalFrameDecoder::new(),
            transport: Transport,
            control: (),
            owner,
            clock: Arc::new(SystemDriverClock),
        };
        let mut bytes =
            serde_json::to_vec(&json!({"id":request["id"],"result":{"sessions":rows}})).unwrap();
        bytes.push(b'\n');
        for chunk in bytes.chunks(8192) {
            pump.accept_idle_stdout_chunk(chunk).unwrap();
        }
        let (mut runtime, _, _, _) = pump.parts.into_parts();
        assert_eq!(
            runtime.take_title_result(),
            if cancelled { None } else { Some(None) }
        );
        assert!(!runtime.title_pending());
        assert!(
            runtime
                .command(sage_acp_core::test_support::prompt_command(
                    "Continue",
                    "foreground",
                    SessionAccessMode::ReadOnly,
                ))
                .is_ok()
        );
    }
}
