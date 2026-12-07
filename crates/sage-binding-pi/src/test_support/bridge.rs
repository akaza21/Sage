use super::*;

pub fn announcement() -> Value {
    json!({"type":"extension_ui_request","method":"setStatus","statusKey":"sage.pi.ready.v1",
        "statusText":json!({"version":1,"digest":crate::bridge::install::digest()}).to_string()})
}

pub fn bridge_writes(runtime: &PiRuntime) -> u8 {
    runtime.bridge.as_ref().unwrap().writes
}

pub struct Journey {
    pub runtime: PiRuntime,
    pub root: std::path::PathBuf,
    _guard: Option<Box<dyn std::any::Any + Send + Sync>>,
}
pub struct FileMapper(pub std::path::PathBuf);
impl ResourceMapper for FileMapper {
    fn map_existing(
        &self,
        path: &str,
    ) -> Result<SafeResourceRef, sage_acp_protocol::intent::UnavailableResourceReason> {
        let path = std::path::Path::new(path)
            .strip_prefix(&self.0)
            .map_err(|_| sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)?;
        SafeResourceRef::new(
            SageRootId::parse("root-pi").unwrap(),
            path.to_str().unwrap(),
        )
        .map_err(|_| sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
    }
}
impl Journey {
    #[cfg(test)]
    pub fn new(mode: SessionAccessMode) -> Self {
        Self::with_bridge(mode, true)
    }
    #[cfg(test)]
    pub fn with_bridge(mode: SessionAccessMode, bridge: bool) -> Self {
        let root = sage_test_support::temp_dir::TestTempDir::new("sage-pi-journey");
        Self::with_bridge_in(root.path(), mode, bridge).with_guard(Box::new(root))
    }
    pub fn new_in(root: &std::path::Path, mode: SessionAccessMode) -> Self {
        Self::with_bridge_in(root, mode, true)
    }
    pub fn with_bridge_in(root: &std::path::Path, mode: SessionAccessMode, bridge: bool) -> Self {
        let mut runtime = fixture_runtime(99);
        if bridge {
            runtime.enable_bridge(
                sage_workspace::Workspace::open("project", "root-pi", root).unwrap(),
            );
            runtime.ingest(&frame(announcement()), &Mapper).unwrap();
        }
        ready(&mut runtime);
        let mut journey = Self {
            runtime,
            root: root.to_path_buf(),
            _guard: None,
        };
        journey.turn("bridge-turn", mode);
        journey
    }
    pub fn from_parts(runtime: PiRuntime, root: std::path::PathBuf) -> Self {
        Self {
            runtime,
            root,
            _guard: None,
        }
    }
    pub fn with_guard(mut self, guard: Box<dyn std::any::Any + Send + Sync>) -> Self {
        self._guard = Some(guard);
        self
    }
    pub fn turn(&mut self, client: &str, mode: SessionAccessMode) {
        let egress = self
            .runtime
            .command(AdapterCommand::Prompt {
                prompt: Prompt::new("prompt", "write").unwrap(),
                client_message_id: RequiredText::new("client", client).unwrap(),
                access_mode: mode,
            })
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
        self.runtime.ingest(&frame(json!({"type":"extension_ui_request", "method":"input","id":id,"title":title,"placeholder":placeholder})), &FileMapper(self.root.to_path_buf())).unwrap()
    }
    pub fn allow(&mut self) {
        let egress = self
            .runtime
            .command(AdapterCommand::ResolvePermission {
                request_id: SageServerRequestId::parse("prepare-1").unwrap(),
                decision: PermissionDecision::AllowOnce,
            })
            .unwrap();
        assert_eq!(deliver(&mut self.runtime, egress)["value"], "approved");
    }
}
