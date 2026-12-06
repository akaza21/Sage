use super::*;

#[test]
fn retrying_a_cancelled_title_read_absorbs_oversized_old_replies() {
    let mut fixture = running("retry-title");
    fixture.runtime.start_title("").unwrap();
    let first = poll(&mut fixture.runtime);
    fixture.runtime.cancel_title();
    fixture.runtime.start_title("").unwrap();
    let second = poll(&mut fixture.runtime);
    fixture
        .runtime
        .discard_invalid_response(&frame(
            json!({"id":first["id"],"result":{"sessions":vec![0;513]}}),
        ))
        .unwrap();
    assert!(fixture.runtime.title_pending());
    fixture.runtime.ingest(&frame(json!({"id":second["id"],"result":{"sessions":[{"sessionId":SESSION,"title":"Check retry title reads"}]}})), &Mapper).unwrap();
    assert_eq!(
        fixture.runtime.take_title_result(),
        Some(Some("Check retry title reads".into()))
    );
}

fn poll(runtime: &mut NativeRuntime) -> Value {
    let egress = runtime.poll_title().expect("due read");
    serde_json::from_slice(egress.frame().payload()).unwrap()
}

#[test]
fn existing_titles_keep_short_phrases_issue_identifiers_and_chinese_text() {
    for title in ["Fix tests", "Fix issue #443", "修复测试失败"] {
        let mut fixture = running("existing-title");
        fixture.runtime.start_title("").unwrap();
        let request = poll(&mut fixture.runtime);
        fixture.runtime.ingest(&frame(json!({"id":request["id"],"result":{"sessions":[{"sessionId":SESSION,"title":title}]}})), &Mapper).unwrap();
        assert_eq!(
            fixture.runtime.take_title_result(),
            Some(Some(title.into()))
        );
    }
}

#[test]
fn selects_only_the_bound_id_and_rereads_a_default_once_without_paging() {
    let mut fixture = running("read-title");
    fixture.runtime.start_title("ignored").unwrap();
    let first = poll(&mut fixture.runtime);
    assert_eq!(first["method"], "session/list");
    assert!(first["params"]["cwd"].is_string());
    assert!(first["params"].get("cursor").is_none());
    let reply = |id: &Value, title: &str| {
        json!({"jsonrpc":"2.0","id":id,"result":{
        "sessions":[{"sessionId":"foreign","title":"Never use this title"},
            {"sessionId":SESSION,"title":title}],"nextCursor":"do-not-follow"}})
    };
    let batch = fixture
        .runtime
        .ingest(
            &frame(reply(
                &first["id"],
                "New session - 2026-11-21T12:00:00.000Z",
            )),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        batch.events(),
        [sage_acp_core::adapter::AdapterEvent::Absorbed]
    ));
    assert_eq!(fixture.runtime.take_title_result(), None);
    assert!(fixture.runtime.poll_title().is_none());
    std::thread::sleep(std::time::Duration::from_millis(510));
    let second = poll(&mut fixture.runtime);
    fixture
        .runtime
        .ingest(&frame(reply(&first["id"], "Untitled")), &Mapper)
        .unwrap();
    assert_eq!(
        fixture.runtime.take_title_result(),
        None,
        "a duplicate first page cannot consume the reread"
    );
    assert!(fixture.runtime.title_pending());
    fixture
        .runtime
        .ingest(
            &frame(reply(&second["id"], "Investigate empty sidebar chats")),
            &Mapper,
        )
        .unwrap();
    assert_eq!(
        fixture.runtime.take_title_result(),
        Some(Some("Investigate empty sidebar chats".into()))
    );
    assert!(!fixture.runtime.title_pending());
    assert!(fixture.runtime.poll_title().is_none());
}

#[test]
fn a_second_default_absent_id_or_oversized_page_keeps_the_local_title() {
    for rows in [
        json!([]),
        json!([{"sessionId":"foreign","title":"Useful but foreign title"}]),
        json!([{"sessionId":SESSION,"title":"Untitled"}]),
        json!(vec![
            json!({"sessionId":SESSION,"title":"Useful bounded title"});
            101
        ]),
    ] {
        let mut fixture = running("read-title-fallback");
        fixture.runtime.start_title("").unwrap();
        for _ in 0..2 {
            if !fixture.runtime.title_pending() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(510));
            let request = poll(&mut fixture.runtime);
            fixture
                .runtime
                .ingest(
                    &frame(json!({"id":request["id"],"result":{"sessions":rows}})),
                    &Mapper,
                )
                .unwrap();
        }
        assert_eq!(fixture.runtime.take_title_result(), Some(None));
        assert!(fixture.runtime.poll_title().is_none());
    }
}

#[test]
fn cancelled_and_failed_reads_absorb_late_results_and_release_capacity() {
    let mut fixture = running("cancel-title");
    fixture.runtime.start_title("").unwrap();
    let request = poll(&mut fixture.runtime);
    fixture.runtime.cancel_title();
    fixture.runtime.ingest(&frame(json!({"id":request["id"],"result":{"sessions":[{"sessionId":SESSION,"title":"A late generated title"}]}})), &Mapper).unwrap();
    assert!(!fixture.runtime.title_pending());
    assert_eq!(fixture.runtime.take_title_result(), None);
}

#[test]
fn partially_written_title_read_blocks_foreground_commands() {
    let mut fixture = running("partial-title");
    fixture.runtime.start_title("").unwrap();
    let egress = fixture.runtime.poll_title().unwrap();
    let outcome = sage_acp_core::transport::FrameWriteOutcome::DeliveryUnknown { bytes_written: 7 };
    fixture
        .runtime
        .resolve_egress(egress.into_token(), EgressResolution::from(outcome))
        .unwrap();
    assert!(fixture.runtime.title_requires_teardown());
    assert!(
        fixture
            .runtime
            .command(AdapterCommand::Prompt {
                prompt: Prompt::new("prompt", "Continue").unwrap(),
                client_message_id: RequiredText::new("client", "foreground").unwrap(),
                access_mode: SessionAccessMode::ReadOnly,
            })
            .is_err()
    );
}

#[test]
fn title_read_starts_during_an_active_turn_and_absorbs_session_list_without_disrupting_prompt() {
    let mut fixture = running("mid-turn-title");
    let prompt_egress = fixture
        .runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Can we inspect the sidebar layout?").unwrap(),
            client_message_id: RequiredText::new("client", "turn-1").unwrap(),
            access_mode: SessionAccessMode::ReadOnly,
        })
        .unwrap();
    let prompt_req = written(&mut fixture.runtime, prompt_egress);

    fixture.runtime.start_title("User:\nprompt").unwrap();
    assert!(fixture.runtime.title_pending());
    assert!(fixture.runtime.poll_title().is_none());
    std::thread::sleep(std::time::Duration::from_millis(2_050));
    let list_egress = fixture.runtime.poll_title().expect("due mid-turn read");
    let list_req = written(&mut fixture.runtime, list_egress);
    assert_eq!(list_req["method"], "session/list");

    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": list_req["id"],
                "result": {
                    "sessions": [{"sessionId": SESSION, "title": "Inspect sidebar layout"}]
                }
            })),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(
        batch.events(),
        [sage_acp_core::adapter::AdapterEvent::Absorbed]
    ));
    assert_eq!(
        fixture.runtime.take_title_result(),
        Some(Some("Inspect sidebar layout".into()))
    );
    assert!(!fixture.runtime.title_pending());

    let done = fixture
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": prompt_req["id"],
                "result": {"stopReason": "end_turn"}
            })),
            &Mapper,
        )
        .unwrap();
    assert!(done.events().iter().any(|event| matches!(
        event,
        AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }
    )));
}
