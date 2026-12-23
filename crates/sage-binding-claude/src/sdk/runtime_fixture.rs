use serde_json::{Value, json};

use super::*;
use sage_acp_core::FrameReader;
use sage_acp_protocol::intent::{SafeResourceRef, UnavailableResourceReason};

pub struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        absolute_path
            .strip_prefix("/w/")
            .map(|relative| {
                SafeResourceRef::new(
                    sage_acp_protocol::contract::SageRootId::parse("root-claude-sdk").unwrap(),
                    relative,
                )
                .unwrap()
            })
            .ok_or(UnavailableResourceReason::Foreign)
    }
}

pub fn frame(value: Value) -> Frame {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(FrameReader::new(bytes.as_slice()).read_frame())
        .unwrap()
        .unwrap()
}

pub(in crate::sdk) fn runtime() -> ClaudeSdkRuntime {
    runtime_at("/w")
}

pub(in crate::sdk) fn runtime_at(native_root: &str) -> ClaudeSdkRuntime {
    let mut runtime = ClaudeSdkRuntime {
        bridge: None,
        translator: SdkTranslator::default(),
        capabilities: None,
        active: None,
        next_turn_seq: 0,
        denials: BTreeMap::new(),
        next_denial_sequence: 0,
        next_egress_id: 0,
        pending_session_open: None,
        pending_config: false,
        selected_mode: None,
        sanctioned_mode: None,
        refusal_detail: None,
        deferred: Vec::new(),
        delivery_unknown: None,
        native: None,
        usage: Arc::default(),
        sent: Vec::new(),
        steering: Default::default(),
        started: None,
        launch: None,
        binding: Arc::new(AdmittedClaudeSdkBinding::for_test()),
        root: None,
        mcp: Default::default(),
        logged_init_tools: false,
        artifact_stream: Default::default(),
        cwd: None,
        titles: Default::default(),
        epoch: RuntimeEpoch::new(1).unwrap(),
        session_id: SageAgentSessionId::parse("session-claude-sdk").unwrap(),
        held: Default::default(),
    };
    runtime.bind_activation(&ActivationMode::New {
        native_root: native_root.into(),
        model: None,
    });
    runtime
}

pub(in crate::sdk) fn send(runtime: &mut ClaudeSdkRuntime, command: AdapterCommand) -> Value {
    let egress = runtime.command(command).unwrap();
    let sdk = serde_json::from_slice(egress.frame().payload()).unwrap();
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .unwrap();
    sdk
}

pub(in crate::sdk) fn reply(
    runtime: &mut ClaudeSdkRuntime,
    request: &Value,
    response: Value,
) -> Vec<AdapterEvent> {
    feed(
        runtime,
        json!({"type":"control_response","response":{"subtype":"success","request_id":request["request_id"],"response":response}}),
    )
}

pub(in crate::sdk) fn feed(runtime: &mut ClaudeSdkRuntime, sdk: Value) -> Vec<AdapterEvent> {
    let (events, _) = runtime.ingest(&frame(sdk), &Mapper).unwrap().into_parts();
    events
}

pub(in crate::sdk) fn ready() -> ClaudeSdkRuntime {
    readied(runtime())
}

pub(in crate::sdk) fn ready_for(
    session_id: SageAgentSessionId,
    external_session: &str,
) -> ClaudeSdkRuntime {
    let mut runtime = runtime();
    runtime.session_id = session_id;
    runtime.bind_activation(&ActivationMode::Resume {
        external_session_id: ExternalId::new("externalSessionId", external_session).unwrap(),
        native_root: "/w".into(),
        model: None,
        rewind_at: None,
    });
    readied(runtime)
}

fn readied(mut runtime: ClaudeSdkRuntime) -> ClaudeSdkRuntime {
    let initialize = send(&mut runtime, AdapterCommand::Initialize);
    let events = reply(
        &mut runtime,
        &initialize,
        json!({"commands":[{"name":"review","description":"Review changes"},
            {"name":"status","description":"A user skill"},
            {"name":"mcp","description":"Manage MCP servers","argumentHint":"[reconnect]","builtin":true,"aliases":["servers"]}],
            "current_permission_mode":"default","models":[{"value":"default","displayName":"Default"}]}),
    );
    let [AdapterEvent::Initialized { capabilities: told }] = &events[..] else {
        panic!("initialized: {events:?}");
    };
    let capabilities = runtime.capabilities().unwrap();
    assert_eq!(told, &capabilities);
    assert!(capabilities.resume_session && capabilities.prompt_resources);
    let session = send(
        &mut runtime,
        AdapterCommand::NewSession {
            native_root: "/w".into(),
            model: None,
        },
    );
    let events = reply(&mut runtime, &session, json!({"applied":{}}));
    let AdapterEvent::SessionReady { id, loaded: false } = &events[0] else {
        panic!("session ready first: {events:?}");
    };
    assert_eq!(
        Some(id.external_id.as_str()),
        runtime
            .launch
            .as_ref()
            .map(|launch| launch.session_id.as_str())
    );
    let listed = runtime.available_commands().snapshot().commands;
    let names: Vec<_> = listed.iter().map(|command| command.name.as_str()).collect();
    assert_eq!(names, ["status", "mcp", "review"]);
    let mcp = &listed[1];
    assert_eq!(
        (mcp.description.as_str(), mcp.input_hint.as_deref()),
        ("Manage MCP servers", None)
    );
    assert_eq!(mcp.aliases, ["servers"]);
    assert_eq!(
        serde_json::to_value(mcp).unwrap()["placement"],
        json!({"section":"connections","control":"mcpPanel"})
    );
    assert_eq!(
        listed[0].description,
        "Show the session's model, access, context and usage"
    );
    assert_eq!(
        mcp.dispatch,
        sage_acp_core::CommandDispatch::Panel(sage_acp_core::CommandPanel::Mcp)
    );
    assert!(runtime.session_config().is_some());
    runtime
}

impl ClaudeSdkRuntime {
    pub(in crate::sdk) fn launch_session(&self) -> &str {
        &self.launch.as_ref().unwrap().session_id
    }
}
