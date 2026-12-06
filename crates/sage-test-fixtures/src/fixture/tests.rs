use std::collections::BTreeSet;
use std::ffi::OsString;

use serde_json::Value;

use sage_core::limits::LIMITS;

use super::cases::FixtureInvocation;
use super::generated_cases::FROZEN_CASES;
use super::interpreter::classify;
use super::*;

#[test]
fn fixture_accepts_only_exact_frozen_arguments() {
    assert_eq!(
        run(["--case", "unknown", "--seed", "0"].map(OsString::from)),
        Err(FixtureError::InvalidArguments)
    );
    assert_eq!(
        run(["--case", "frame-invalid-utf8", "--seed", "invalid",].map(OsString::from)),
        Err(FixtureError::InvalidArguments)
    );
    assert!(
        FixtureInvocation::parse(
            ["--case", "frame-invalid-utf8", "--seed", "7"].map(OsString::from)
        )
        .is_ok()
    );
    for case in [
        "characterization-two-turn-success",
        "characterization-cancel-reuse",
        "codex-journey-turn-success",
    ] {
        let invocation =
            FixtureInvocation::parse(["--case", case, "--seed", "0"].map(OsString::from)).unwrap();
        let steps: Vec<Value> = serde_json::from_str(invocation.steps_json).unwrap();
        assert!(
            steps
                .iter()
                .any(|step| { step.get("kind") == Some(&Value::String("codexInitialize".into())) })
        );
        assert!(steps.iter().any(|step| {
            step.get("shape") == Some(&Value::String("codexInitializeResult".into()))
        }));
        assert!(!invocation.steps_json.contains("fixture/"));
    }
}

#[test]
fn only_a_claude_code_sdk_case_takes_the_harness_arguments_after_its_seed() {
    let session = "0b7d6c8e-3c1a-4f7e-9a51-2f6d8c1e4b90";
    let invocation = FixtureInvocation::parse(
        [
            "--case",
            "claude-sdk-fork",
            "--seed",
            "0",
            "--session-id",
            session,
        ]
        .map(OsString::from),
    )
    .unwrap();
    assert_eq!(invocation.harness_args, ["--session-id", session]);
    for refused in [
        vec![
            "--case",
            "codex-config-resume",
            "--seed",
            "0",
            "--session-id",
            session,
        ],
        vec!["--seed", "0", "--case", "claude-sdk-fork"],
    ] {
        assert_eq!(
            FixtureInvocation::parse(refused.into_iter().map(OsString::from)).err(),
            Some(FixtureError::InvalidArguments)
        );
    }
    let many = ["--case", "claude-sdk-fork", "--seed", "0"]
        .into_iter()
        .chain(std::iter::repeat_n("--verbose", 17));
    assert!(FixtureInvocation::parse(many.map(OsString::from)).is_err());
    let long = "x".repeat(257);
    let too_long = [
        "--case",
        "claude-sdk-fork",
        "--seed",
        "0",
        "--resume",
        long.as_str(),
    ];
    assert!(FixtureInvocation::parse(too_long.map(OsString::from)).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut args = ["--case", "claude-sdk-fork", "--seed", "0", "--resume"]
            .map(OsString::from)
            .to_vec();
        args.push(OsString::from_vec(vec![0xff, 0xfe]));
        assert!(FixtureInvocation::parse(args).is_err());
    }
}

#[test]
fn all_178_frozen_case_ids_and_steps_are_unique_bounded_and_recognized() {
    assert_eq!(FROZEN_CASES.len(), 178);
    let mut ids = BTreeSet::new();
    for fixture_case in FROZEN_CASES {
        assert!(
            ids.insert(fixture_case.id),
            "duplicate fixture ID {}",
            fixture_case.id
        );
        assert!(!fixture_case.id.is_empty());
        assert!(fixture_case.steps_json.len() as u64 <= LIMITS.fixture.instruction_bytes_per_case);
        let steps: Vec<Value> = serde_json::from_str(fixture_case.steps_json).unwrap();
        assert!(steps.len() as u64 <= LIMITS.fixture.steps_per_case);
        for step in steps {
            let op = step.get("op").and_then(Value::as_str).unwrap();
            classify(op).unwrap_or_else(|_| panic!("unrecognized fixture operation {op}"));
        }
        let oracle: Value = serde_json::from_str(fixture_case.oracle_json).unwrap();
        assert!(oracle.as_object().is_some_and(|fields| !fields.is_empty()));
    }
}

#[test]
fn child_runner_rejects_host_owned_case_before_execution() {
    assert_eq!(
        run(["--case", "runtime-epoch-item-mismatch", "--seed", "0",].map(OsString::from)),
        Err(FixtureError::HostOracleRequired)
    );
}

#[test]
fn deferred_native_control_case_cannot_be_claimed_by_the_foundation_fixture() {
    assert_eq!(
        run(["--case", "native-fork-correlated-success", "--seed", "0",].map(OsString::from)),
        Err(FixtureError::DeferredCase)
    );
}

#[test]
fn fixture_adapter_requires_written_prompt_and_emits_one_bounded_text_lifecycle() {
    use crate::fixture::adapter::FixtureAdapter;
    use sage_acp_core::{
        adapter::{AdapterCommand, AdapterEvent, EgressResolution, HarnessAdapter, ResourceMapper},
        prompt::Prompt,
        transport::IncrementalFrameDecoder,
    };
    use sage_acp_protocol::{
        contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
        intent::{ExternalId, SafeResourceRef, UnavailableResourceReason},
        lifecycle::{ItemLifecycle, TurnState},
    };

    struct Mapper;
    impl ResourceMapper for Mapper {
        fn map_existing(
            &self,
            _absolute_path: &str,
        ) -> Result<SafeResourceRef, UnavailableResourceReason> {
            Err(UnavailableResourceReason::Unsupported)
        }
    }

    fn frame(shape: &str) -> sage_acp_core::transport::Frame {
        let bytes =
            format!("{{\"jsonrpc\":\"2.0\",\"method\":\"fixture/{shape}\",\"params\":{{}}}}\n");
        IncrementalFrameDecoder::new()
            .push_chunk(bytes.as_bytes())
            .unwrap()
            .unwrap()
    }

    let mut adapter = FixtureAdapter::new(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("fixture-session").unwrap(),
        ExternalId::new("externalSession", "fixture-external-session").unwrap(),
    )
    .unwrap();
    let egress = adapter
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "read only").unwrap(),
            client_message_id: RequiredText::new("message", "message-1").unwrap(),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .unwrap();
    assert!(matches!(
        adapter.ingest(&frame("textStart"), &Mapper),
        Err(sage_acp_core::adapter::AdapterRuntimeError::Operation)
    ));
    adapter
        .resolve_egress(egress.token().clone(), EgressResolution::Queued)
        .unwrap();
    adapter
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .unwrap();

    let start = adapter.ingest(&frame("textStart"), &Mapper).unwrap();
    assert!(matches!(
        start.events(),
        [
            AdapterEvent::Turn {
                state: TurnState::Running,
                ..
            },
            AdapterEvent::Item {
                lifecycle: ItemLifecycle::Started,
                ..
            }
        ]
    ));
    let delta = adapter.ingest(&frame("textDelta"), &Mapper).unwrap();
    assert!(matches!(
        delta.events(),
        [AdapterEvent::Item {
            lifecycle: ItemLifecycle::Streaming,
            ..
        }]
    ));
    let item = adapter.ingest(&frame("textComplete"), &Mapper).unwrap();
    assert!(matches!(
        item.events(),
        [AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            ..
        }]
    ));
    let turn = adapter.ingest(&frame("turnComplete"), &Mapper).unwrap();
    assert!(matches!(
        turn.events(),
        [AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }]
    ));
}
