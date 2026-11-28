//! What a Pi tool row shows once Pi ends it: the command it ran, its exit
//! code, the path a failed read asked for, and a declined approval.
use super::*;
use sage_acp_protocol::{intent::UnavailableResourceReason, lifecycle::ToolState};

/// Nothing exists yet; a missing absolute path under the root keeps its name.
struct MissingMapper(PathBuf);
impl ResourceMapper for MissingMapper {
    fn map_existing(&self, _path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Missing)
    }
    fn map_missing_display(&self, path: &str) -> Option<SafeResourceRef> {
        let relative = std::path::Path::new(path).strip_prefix(&self.0).ok()?;
        SafeResourceRef::new(
            SageRootId::parse("root-pi").unwrap(),
            relative.to_str()?.replace('\\', "/"),
        )
        .ok()
    }
}

fn tool_row(batch: &AdapterBatch) -> (&Option<ToolState>, &NormalizedPayload) {
    match batch.events() {
        [
            AdapterEvent::Item {
                tool_state,
                payload: payload @ NormalizedPayload::ToolCall { .. },
                ..
            },
        ] => (tool_state, payload),
        events => panic!("not one tool row: {events:?}"),
    }
}

#[test]
fn a_declined_shell_row_shows_its_command_and_ends_declined() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    let started = j
        .runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"tool-1",
                "toolName":"bash","args":{"command":"rm -rf build"}})),
            &Mapper,
        )
        .unwrap();
    let (_, NormalizedPayload::ToolCall { input_summary, .. }) = tool_row(&started) else {
        unreachable!()
    };
    assert_eq!(input_summary.as_ref().unwrap().as_str(), "rm -rf build");
    j.dialog(
        "prepare-1",
        "sage.pi.prepare.v1",
        &json!({"version":1,"toolCallId":"tool-1","tool":"bash",
            "args":{"command":"rm -rf build"}})
        .to_string(),
    );
    let deny = j
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("prepare-1").unwrap(),
            decision: PermissionDecision::Deny(None),
        })
        .unwrap();
    j.runtime.commit_mandatory_egress(deny.token()).unwrap();
    let refusal = deliver(&mut j.runtime, deny)["value"].clone();
    let ended = j
        .runtime
        .ingest(
            &frame(json!({"type":"tool_execution_end","toolCallId":"tool-1",
                "toolName":"bash","isError":true,
                "result":{"content":[{"type":"text","text":refusal}]}})),
            &Mapper,
        )
        .unwrap();
    assert_eq!(tool_row(&ended).0, &Some(ToolState::Declined));
}

#[test]
fn a_shell_row_keeps_its_exit_code_and_a_failed_read_keeps_its_path() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"sh",
                "toolName":"bash","args":{"command":"exit 3"}})),
            &Mapper,
        )
        .unwrap();
    let ended = j
        .runtime
        .ingest(
            &frame(
                json!({"type":"tool_execution_end","toolCallId":"sh","toolName":"bash",
                "isError":true,"result":{
                    "content":[{"type":"text","text":"Command exited with code 3"}],
                    "structuredContent":{"output":"","truncated":false,"exit_code":3}}}),
            ),
            &Mapper,
        )
        .unwrap();
    let (state, NormalizedPayload::ToolCall { execution, .. }) = tool_row(&ended) else {
        unreachable!()
    };
    assert_eq!(state, &Some(ToolState::Failed));
    assert_eq!(execution.exit_code, Some(3));

    // Pi resolves a relative path against the project root, as Sage does.
    let root = j
        .runtime
        .bridge
        .as_ref()
        .unwrap()
        .workspace
        .root()
        .to_owned();
    let started = j
        .runtime
        .ingest(
            &frame(json!({"type":"tool_execution_start","toolCallId":"rd",
                "toolName":"read","args":{"path":"docs/missing.md"}})),
            &MissingMapper(root),
        )
        .unwrap();
    let (
        _,
        NormalizedPayload::ToolCall {
            label, locations, ..
        },
    ) = tool_row(&started)
    else {
        unreachable!()
    };
    assert_eq!(label.as_str(), "Read docs/missing.md");
    assert!(matches!(
        locations.as_slice(),
        [SafeResourceLocation::Unavailable {
            reason: UnavailableResourceReason::Missing,
            display_resource: Some(_),
            ..
        }]
    ));
}
