use super::*;

#[tokio::test]
async fn pi_pump_optional_refresh_skips_full_command_capacity_and_retries() {
    let fixture = Fixture::new();
    let (refresh, mut pending, filled) = saturated(ready_adapter().inner);
    let mut pump = fixture.pump_adapter(refresh);
    start(&mut pump).await;
    let mut skipped = Capture::default();
    pump.flush_one(&mut skipped).unwrap();
    assert!(
        skipped.0.is_empty(),
        "optional refresh must skip saturated capacity"
    );
    pending.push(filled.lock().unwrap().take().unwrap());
    for command in pending {
        pump.push_stdout_chunk(
            &reply(
                &command,
                json!({"models":[
                    {"provider":"openai","id":"gpt","name":"GPT"}
                ]}),
            ),
            5,
        )
        .await
        .unwrap();
    }
    settle(&mut pump).await;
    let idle = pump
        .try_into_completed_parts()
        .unwrap_or_else(|_| panic!("idle handoff"));
    fixture.add_turn(1);
    let mut pump = idle
        .bind_turn(fixture.intent(1).active_turn)
        .unwrap_or_else(|_| panic!("second turn"));
    start_turn(&mut pump, 1).await;
    let mut transport = Capture::default();
    pump.flush_one(&mut transport).unwrap();
    assert_eq!(transport.0.len(), 1);
    assert_eq!(
        transport.0[0]["type"], "get_state",
        "deferred refresh survives capacity failure"
    );
    pump.push_stdout_chunk(
        &reply(
            &transport.0[0],
            json!({
                "model":{"provider":"openai","id":"gpt"},"thinkingLevel":"high"
            }),
        ),
        6,
    )
    .await
    .unwrap();
    pump.flush_one(&mut transport).unwrap();
    assert_eq!(transport.0.len(), 2);
    assert_eq!(transport.0[1]["type"], "get_available_thinking_levels");
    pump.push_stdout_chunk(&reply(&transport.0[1], json!({"levels":["high","max"]})), 7)
        .await
        .unwrap();
    assert!(!pump.config_pending());
    settle(&mut pump).await;
    assert!(!pump.teardown_required());
    fixture.finish().await;
}
