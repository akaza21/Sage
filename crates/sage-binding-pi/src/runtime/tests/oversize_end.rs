use super::*;
use sage_acp_core::{BoundedMethodTag, EnvelopeSpec, HarnessAdapter};
use sage_acp_protocol::lifecycle::TurnState;

fn reply(runtime: &mut PiRuntime, message: Value) {
    runtime
        .ingest(
            &frame(json!({"type":"message_start","message":{"role":"assistant","content":[]}})),
            &Mapper,
        )
        .unwrap();
    runtime
        .ingest(
            &frame(json!({"type":"message_end","message":message})),
            &Mapper,
        )
        .unwrap();
}

fn settled(runtime: &mut PiRuntime) -> AdapterBatch {
    runtime
        .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
        .unwrap()
}

#[test]
fn a_dropped_end_of_run_event_still_ends_the_turn_from_the_streamed_reply() {
    let mut runtime = fixture_runtime(31);
    ready(&mut runtime);
    running(&mut runtime);
    assert_eq!(runtime.envelope_spec(), EnvelopeSpec::PI_RPC);
    reply(
        &mut runtime,
        json!({"role":"assistant","content":[],"stopReason":"stop","usage":{"input":7,"output":3,"cacheRead":2}}),
    );
    let _ = runtime
        .oversize_notification(BoundedMethodTag::from_str_sanitized("agent_end"), 2_000_000)
        .unwrap();
    let batch = settled(&mut runtime);
    assert!(
        matches!(
            batch.events(),
            [
                AdapterEvent::Usage {
                    payload: NormalizedPayload::Usage {
                        input_tokens: 9,
                        output_tokens: 3,
                        ..
                    },
                    ..
                },
                AdapterEvent::Turn {
                    state: TurnState::Completed,
                    ..
                }
            ]
        ),
        "{:?}",
        batch.events()
    );
}

#[test]
fn a_dropped_end_of_run_event_keeps_a_failed_reply_failed() {
    let mut runtime = fixture_runtime(32);
    ready(&mut runtime);
    running(&mut runtime);
    reply(
        &mut runtime,
        json!({"role":"assistant","content":[],"stopReason":"error","errorMessage":"rate limited"}),
    );
    let _ = runtime
        .oversize_notification(BoundedMethodTag::from_str_sanitized("agent_end"), 2_000_000)
        .unwrap();
    let batch = settled(&mut runtime);
    assert!(
        batch.events().iter().any(|event| matches!(
            event,
            AdapterEvent::Turn {
                state: TurnState::Failed,
                ..
            }
        )),
        "{:?}",
        batch.events()
    );
}

#[test]
fn settling_without_an_end_of_run_event_is_still_out_of_order_when_nothing_was_dropped() {
    let mut runtime = fixture_runtime(33);
    ready(&mut runtime);
    running(&mut runtime);
    reply(
        &mut runtime,
        json!({"role":"assistant","content":[],"stopReason":"stop"}),
    );
    assert!(
        runtime
            .ingest(&frame(json!({"type":"agent_settled"})), &Mapper)
            .is_err()
    );
}

#[test]
fn pi_envelope_spec_distinguishes_responses_requests_and_notifications() {
    use sage_acp_core::{EnvelopeId, EnvelopeReason, OversizedResponseOutcome, scan_envelope};

    let mut runtime = fixture_runtime(34);
    assert_eq!(runtime.envelope_spec(), EnvelopeSpec::PI_RPC);
    let init = runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize");
    let wire = deliver(&mut runtime, init);
    let pending_id = wire["id"].as_str().expect("string command id");
    let scanned = scan_envelope(
        format!(r#"{{"id":"{pending_id}","type":"response","data":{{}}}}"#).as_bytes(),
        EnvelopeSpec::PI_RPC,
        EnvelopeReason::Oversize,
    );
    assert_eq!(
        runtime.accept_oversized_response(scanned.id.as_ref().unwrap()),
        OversizedResponseOutcome::Violation
    );
    let unknown_str = scan_envelope(
        br#"{"id":"unknown-cmd-id","type":"response","data":{}}"#,
        EnvelopeSpec::PI_RPC,
        EnvelopeReason::Oversize,
    );
    assert_eq!(
        runtime.accept_oversized_response(unknown_str.id.as_ref().unwrap()),
        OversizedResponseOutcome::Unknown
    );
    assert_eq!(
        runtime.accept_oversized_response(&EnvelopeId::Num(999)),
        OversizedResponseOutcome::Unknown
    );
}

#[test]
fn a_retry_after_a_dropped_end_of_run_event_settles_from_the_retried_reply() {
    let mut runtime = fixture_runtime(36);
    ready(&mut runtime);
    running(&mut runtime);
    reply(
        &mut runtime,
        json!({"role":"assistant","content":[],"stopReason":"error","errorMessage":"overloaded"}),
    );
    let _ = runtime
        .oversize_notification(BoundedMethodTag::from_str_sanitized("agent_end"), 2_000_000)
        .unwrap();
    runtime
        .ingest(&frame(json!({"type":"agent_start"})), &Mapper)
        .expect("a new run after a dropped end of run");
    reply(
        &mut runtime,
        json!({"role":"assistant","content":[],"stopReason":"stop"}),
    );
    let _ = runtime
        .oversize_notification(BoundedMethodTag::from_str_sanitized("agent_end"), 2_000_000)
        .unwrap();
    let batch = settled(&mut runtime);
    assert!(
        batch.events().iter().any(|event| matches!(
            event,
            AdapterEvent::Turn {
                state: TurnState::Completed,
                ..
            }
        )),
        "{:?}",
        batch.events()
    );
}
