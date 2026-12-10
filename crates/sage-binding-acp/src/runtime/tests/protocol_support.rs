use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Serialize;
use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEvent, AdapterRuntimeError, ConfigChannel, HarnessAdapter,
    NativeRuntime, ResourceMapper, RuntimeFactory, test_support::json_frame,
    test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ProjectGeneration, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId,
        SageProjectId, SageRootId, SageServerRequestId,
    },
    intent::{
        NormalizedPayload,
        user_input::{UserInputAnswer, UserInputAnswers},
    },
    lifecycle::{ToolState, TurnState},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision, ConfigValue},
};
use sage_project::ProjectRootAuthority;
use sage_test_support::temp_dir::TestTempDir;

use crate::{
    AntigravityBindingRegistration, StandardAcpBindingSource, StandardAcpRuntimeFactory,
    custom_executable::write_test_executable, test_support::written,
};

pub(super) fn scratch(prefix: &str) -> TestTempDir {
    let dir = TestTempDir::unique_in(&sage_test_support::test_paths::temp_dir(), prefix);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

pub(super) fn agy_exe(dir: &Path, payload: &[u8]) -> PathBuf {
    let executable = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    write_test_executable(&executable, payload);
    executable
}

pub(super) struct AgyRuntime {
    pub(super) _dir: TestTempDir,
    pub(super) root: PathBuf,
    pub(super) root_id: SageRootId,
    pub(super) registration: Arc<AntigravityBindingRegistration>,
    pub(super) runtime: NativeRuntime,
    pub(super) owner: RuntimeOwner,
    pub(super) channel: Arc<ConfigChannel>,
}

pub(super) fn agy_runtime(
    dir: TestTempDir,
    root: PathBuf,
    executable: &Path,
    ids: &str,
) -> AgyRuntime {
    agy_runtime_with_profile(dir, root, executable, ids, None)
}

pub(super) fn agy_runtime_with_client_read(
    dir: TestTempDir,
    root: PathBuf,
    executable: &Path,
    ids: &str,
) -> AgyRuntime {
    static READ_ENABLED_PROFILE: std::sync::LazyLock<crate::StandardAcpProfile> =
        std::sync::LazyLock::new(|| {
            let mut profile = *crate::profile_for("antigravity").expect("antigravity profile");
            profile.client_capabilities.read_text_file = true;
            profile
        });
    agy_runtime_with_profile(dir, root, executable, ids, Some(&*READ_ENABLED_PROFILE))
}

fn agy_runtime_with_profile(
    dir: TestTempDir,
    root: PathBuf,
    executable: &Path,
    ids: &str,
    profile_override: Option<&'static crate::StandardAcpProfile>,
) -> AgyRuntime {
    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        executable, "1.5.19",
    ));
    let binding = registration.admitted().expect("admitted");
    let project_id = SageProjectId::parse(format!("project-{ids}")).unwrap();
    let session_id = SageAgentSessionId::parse(format!("session-{ids}")).unwrap();
    let root_id = SageRootId::parse(format!("root-{ids}")).unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let project_root = ProjectRootAuthority::for_test(
        project_id.clone(),
        ProjectGeneration::ZERO,
        root_id.clone(),
        &root,
    )
    .expect("project root");
    let source: Arc<dyn StandardAcpBindingSource> = registration.clone();
    let factory = StandardAcpRuntimeFactory::from_admitted_binding(source, binding, project_root);
    let mut runtime = match profile_override {
        Some(profile) => factory.construct_with_profile(profile, epoch, session_id.clone()),
        None => Box::new(factory)
            .construct(epoch, session_id.clone())
            .expect("construct"),
    };
    let owner = RuntimeOwner {
        project_id,
        chat_id: SageChatId::parse(format!("chat-{ids}")).unwrap(),
        session_id,
        runtime_epoch: epoch,
    };
    let channel = Arc::new(ConfigChannel::default());
    channel.reserve(owner.clone());
    channel.publish(&owner);
    runtime.attach_config(owner.clone(), Arc::clone(&channel));
    AgyRuntime {
        _dir: dir,
        root,
        root_id,
        registration,
        runtime,
        owner,
        channel,
    }
}

pub(super) fn with(mut base: Value, extra: Value) -> Value {
    if let Value::Object(extra) = extra {
        base.as_object_mut().expect("json object").extend(extra);
    }
    base
}

pub(super) fn update(session: &str, update: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session, "update": update}})
}

pub(super) fn reply(id: impl Serialize, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub(super) fn reply_error(id: impl Serialize, error: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

pub(super) fn end_turn(id: impl Serialize) -> Value {
    reply(id, json!({"stopReason": "end_turn"}))
}

pub(super) fn call(id: impl Serialize, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

pub(super) fn fs_read(id: impl Serialize, session: &str, path: impl Serialize) -> Value {
    call(
        id,
        "fs/read_text_file",
        json!({"sessionId": session, "path": path}),
    )
}

pub(super) fn chunk(text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
}

pub(super) fn tool_call(id: &str, fields: Value) -> Value {
    with(
        json!({"sessionUpdate": "tool_call", "toolCallId": id}),
        fields,
    )
}

pub(super) fn tool_update(id: &str, fields: Value) -> Value {
    with(
        json!({"sessionUpdate": "tool_call_update", "toolCallId": id}),
        fields,
    )
}

pub(super) fn completed(id: &str) -> Value {
    tool_update(id, json!({"status": "completed"}))
}

pub(super) fn allow_reject() -> Value {
    json!([
        {"optionId": "allow-once", "kind": "allow_once", "name": "Allow once"},
        {"optionId": "reject-once", "kind": "reject_once", "name": "Deny"}
    ])
}

pub(super) fn allow_only() -> Value {
    json!([{"optionId": "allow-once", "kind": "allow_once", "name": "Allow once"}])
}

pub(super) fn permission(id: impl Serialize, session: &str, tool: Value, options: Value) -> Value {
    call(
        id,
        "session/request_permission",
        json!({"sessionId": session, "toolCall": tool, "options": options}),
    )
}

pub(super) fn form(session: &str, message: &str, properties: Value) -> Value {
    json!({"sessionId": session, "mode": "form", "message": message,
        "requestedSchema": {"type": "object", "properties": properties}})
}

pub(super) fn elicitation(id: impl Serialize, params: Value) -> Value {
    call(id, "elicitation/create", params)
}

pub(super) fn answer(question: &str, option: &str) -> UserInputAnswers {
    UserInputAnswers::new(vec![UserInputAnswer {
        question_id: RequiredText::new("userInputQuestionId", question).unwrap(),
        selected_option: Some(RequiredText::new("userInputSelectedOption", option).unwrap()),
        selected_options: None,
        text: None,
    }])
    .unwrap()
}

pub(super) fn option_intent(
    owner: &RuntimeOwner,
    revision: ConfigRevision,
    id: &str,
    value: &str,
) -> ConfigIntent {
    ConfigIntent {
        owner: owner.clone(),
        expected_config_revision: revision,
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", id).unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("configValue", value).unwrap(),
            },
        },
    }
}

pub(super) fn configured(runtime: &mut NativeRuntime, intent: &ConfigIntent, label: &str) -> Value {
    let egress = runtime.configure(intent).expect(label).expect("egress");
    written(runtime, egress)
}

pub(super) fn has_error(events: &[AdapterEvent]) -> bool {
    events.iter().any(|e| matches!(e, AdapterEvent::Error(_)))
}

pub(super) fn has_error_code(events: &[AdapterEvent], expected: &str) -> bool {
    events.iter().any(|e| {
        matches!(e, AdapterEvent::Error(NormalizedPayload::Error { code, .. }) if code.as_str() == expected)
    })
}

pub(super) fn has_turn(events: &[AdapterEvent], expected: TurnState) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AdapterEvent::Turn { state, .. } if *state == expected))
}

pub(super) fn has_item(events: &[AdapterEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AdapterEvent::Item { .. }))
}

pub(super) fn has_tool_state(events: &[AdapterEvent], expected: ToolState) -> bool {
    events.iter().any(
        |e| matches!(e, AdapterEvent::Item { tool_state: Some(state), .. } if *state == expected),
    )
}

pub(super) fn has_ready(events: &[AdapterEvent], expected: bool) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AdapterEvent::SessionReady { loaded, .. } if *loaded == expected))
}

pub(super) fn has_permission_request(events: &[AdapterEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. }))
}

pub(super) fn permission_id(events: &[AdapterEvent], label: &str) -> SageServerRequestId {
    let id = events
        .iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id.clone()),
            _ => None,
        })
        .expect(label);
    SageServerRequestId::parse(id.as_str()).unwrap()
}

pub(super) trait Drive {
    fn try_feed(
        &mut self,
        value: Value,
        mapper: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError>;
    fn send(&mut self, command: AdapterCommand, label: &str) -> Value;

    fn feed(&mut self, value: Value, mapper: &dyn ResourceMapper, label: &str) -> AdapterBatch {
        self.try_feed(value, mapper).expect(label)
    }

    fn events(
        &mut self,
        value: Value,
        mapper: &dyn ResourceMapper,
        label: &str,
    ) -> Vec<AdapterEvent> {
        self.feed(value, mapper, label).into_parts().0
    }

    fn prompt(&mut self, text: &str, message: &str, mode: SessionAccessMode) -> Value {
        self.send(prompt_command(text, message, mode), "prompt")
    }

    fn open(&mut self, root: &Path) -> Value {
        self.send(
            AdapterCommand::NewSession {
                native_root: root.to_string_lossy().into_owned(),
                model: None,
            },
            "new session",
        )
    }

    fn resolve(
        &mut self,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
        label: &str,
    ) -> Value {
        self.send(
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            },
            label,
        )
    }
}

impl Drive for NativeRuntime {
    fn try_feed(
        &mut self,
        value: Value,
        mapper: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest(&json_frame(&value), mapper)
    }

    fn send(&mut self, command: AdapterCommand, label: &str) -> Value {
        let egress = self.command(command).expect(label);
        written(self, egress)
    }
}

pub(super) fn decline(runtime: &mut NativeRuntime, request_id: SageServerRequestId, label: &str) {
    let deny = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id,
            decision: PermissionDecision::Deny(None),
        })
        .expect(label);
    runtime
        .commit_mandatory_egress(deny.token())
        .expect("commit deny");
    written(runtime, deny);
}
