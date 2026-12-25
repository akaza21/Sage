use super::*;
use crate::bridge::Refusal;
use sage_test_support::temp_dir::TestTempDir;

pub fn announcement() -> Value {
    json!({"type":"extension_ui_request","method":"setStatus","statusKey":"sage.pi.ready.v1",
        "statusText":json!({"version":1,"digest":crate::bridge::install::digest()}).to_string()})
}

pub struct Journey {
    pub runtime: PiRuntime,
    pub root: TestTempDir,
}
pub struct FileMapper(pub std::path::PathBuf);
impl ResourceMapper for FileMapper {
    fn map_existing(&self, path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let path = std::path::Path::new(path)
            .strip_prefix(&self.0)
            .map_err(|_| UnavailableResourceReason::Unsupported)?;
        SafeResourceRef::new(
            SageRootId::parse("root-pi").unwrap(),
            path.to_str().unwrap(),
        )
        .map_err(|_| UnavailableResourceReason::Unsupported)
    }
}
impl Journey {
    pub fn new(mode: SessionAccessMode) -> Self {
        Self::with_bridge(mode, true)
    }
    pub fn with_bridge(mode: SessionAccessMode, bridge: bool) -> Self {
        let root = TestTempDir::new("sage-pi-journey");
        let mut runtime = fixture_runtime(99);
        if bridge {
            runtime.enable_bridge(
                sage_workspace::Workspace::open("project", "root-pi", root.path()).unwrap(),
            );
            runtime.ingest(&frame(announcement()), &Mapper).unwrap();
        }
        ready(&mut runtime);
        let mut journey = Self { runtime, root };
        journey.turn("bridge-turn", mode);
        journey
    }
    pub fn turn(&mut self, client: &str, mode: SessionAccessMode) {
        let egress = self
            .runtime
            .command(sage_acp_core::test_support::prompt_command(
                "write", client, mode,
            ))
            .unwrap();
        let sent = deliver(&mut self.runtime, egress);
        self.runtime
            .ingest(&response(&sent, Value::Null), &Mapper)
            .unwrap();
        self.runtime
            .ingest(&frame(json!({"type":"agent_start"})), &Mapper)
            .unwrap();
    }
    pub fn settle(&mut self) {
        self.runtime
            .ingest(&frame(json!({"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"stop","usage":{"input":2,"output":1}}],"willRetry":false})), &Mapper)
            .unwrap();
        let batch = self
            .runtime
            .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
            .unwrap();
        assert!(
            batch.events().iter().any(
                |event| matches!(event, AdapterEvent::Turn { state, .. } if state.is_terminal())
            )
        );
    }
    pub fn prepare(&mut self, tool: &str, args: Value) -> AdapterBatch {
        self.prepare_as("tool-1", "prepare-1", tool, args)
    }
    pub fn prepare_as(&mut self, tool_id: &str, id: &str, tool: &str, args: Value) -> AdapterBatch {
        self.runtime.ingest(&frame(json!({"type":"tool_execution_start","toolCallId":tool_id,"toolName":tool,"args":args})), &Mapper).unwrap();
        self.dialog(
            id,
            "sage.pi.prepare.v1",
            &json!({"version":1,"toolCallId":tool_id,"tool":tool,"args":args}).to_string(),
        )
    }
    pub fn dialog(&mut self, id: &str, title: &str, placeholder: &str) -> AdapterBatch {
        self.runtime.ingest(&frame(json!({"type":"extension_ui_request", "method":"input","id":id,"title":title,"placeholder":placeholder})), &FileMapper(self.root.path().to_path_buf())).unwrap()
    }
    pub fn commit(&mut self) -> AdapterBatch {
        self.dialog("commit-1", "sage.pi.commit.v1", "tool-1")
    }
    pub fn answer(&mut self, id: &str, decision: PermissionDecision) -> Value {
        let egress = self
            .runtime
            .command(AdapterCommand::ResolvePermission {
                request_id: SageServerRequestId::parse(id).unwrap(),
                decision,
            })
            .unwrap();
        if egress.token().is_mandatory() {
            self.runtime
                .commit_mandatory_egress(egress.token())
                .unwrap();
        }
        deliver(&mut self.runtime, egress)["value"].clone()
    }
    pub fn allow(&mut self) {
        assert_eq!(
            self.answer("prepare-1", PermissionDecision::AllowOnce),
            "approved"
        );
    }
    pub fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(name)).ok()
    }
    pub fn assert_nothing_pending(&self) {
        assert!(self.runtime.bridge.as_ref().unwrap().pending.is_none());
    }
}

pub fn asks(batch: &AdapterBatch) -> bool {
    matches!(
        batch.events(),
        [
            AdapterEvent::Item {
                tool_state: Some(ToolState::WaitingForApproval),
                ..
            },
            AdapterEvent::PermissionRequest { .. }
        ]
    )
}

pub fn reply(batch: &AdapterBatch) -> Value {
    request(&batch.egress()[0])["value"].clone()
}

#[track_caller]
pub fn assert_refused(batch: &AdapterBatch, refusal: Refusal) {
    assert!(batch.events().is_empty(), "{:?}", batch.events());
    assert_eq!(reply(batch), refusal.message());
}
