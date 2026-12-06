use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::{Lane, handle};
use crate::devtools::transport::CdpTransport;
use sage_acp_service::browser::developer::DEVELOPER_OBJECT_GROUP;
use sage_acp_service::browser::{BrowserAction, BrowserCommand, BrowserFailure, BrowserResult};

fn object_marker() -> Value {
    json!({"kind":"object", "preview":false, "reason":"not-inspectable-within-budget"})
}

fn cdp(lane: &mut Lane, method: &str, params: Value) -> Result<BrowserResult, BrowserFailure> {
    lane.run(BrowserCommand::Cdp {
        method: method.into(),
        params: params.as_object().cloned().unwrap_or_else(Map::new),
    })
}

fn evaluate(lane: &mut Lane, expression: &str) -> Result<Value, BrowserFailure> {
    match cdp(
        lane,
        "Runtime.evaluate",
        json!({"expression": expression, "returnByValue": true}),
    )? {
        BrowserResult::Cdp { result } => Ok(result["result"]["value"].clone()),
        other => panic!("cdp result: {other:?}"),
    }
}

pub fn run_script_value_returns(mut lane: Lane) {
    assert_eq!(
        evaluate(&mut lane, "document.title.length > 0 && 6 * 7").unwrap(),
        json!(42)
    );
    assert_eq!(
        evaluate(&mut lane, "({nested: {answer: 42}})").unwrap(),
        object_marker()
    );
    evaluate(&mut lane, "window.__developerMark = 'set'").unwrap();
    assert_eq!(lane.evaluate("window.__developerMark"), json!("set"));
}

pub fn run_lexical_declarations_preserved(mut lane: Lane) {
    evaluate(&mut lane, "let sageLet = 19; const sageConst = 23;").unwrap();
    assert_eq!(
        evaluate(&mut lane, "sageLet + sageConst").unwrap(),
        json!(42)
    );
    evaluate(&mut lane, "sageLet += 1").unwrap();
    assert_eq!(
        evaluate(&mut lane, "sageLet + sageConst").unwrap(),
        json!(43)
    );
}

pub fn run_result_serialization_preserves_state(mut lane: Lane) {
    lane.evaluate(
        "window.__serializationEffects = 0; \
         window.__safeDeveloperResult = {answer: 42, \
           get change() { window.__serializationEffects++; return 1; }, \
           toJSON() { window.__serializationEffects++; return 'changed'; }}; \
         window.__proxyDeveloperResult = new Proxy({}, { \
           ownKeys() { window.__serializationEffects++; return []; }}); \
         window.__pureProxyDeveloperResult = new Proxy({answer: 42}, { \
           ownKeys() { return ['answer']; }}); true",
    );
    for guarded in [false, true] {
        let result = cdp(
            &mut lane,
            "Runtime.evaluate",
            json!({"expression": "window.__safeDeveloperResult", "throwOnSideEffect": guarded}),
        )
        .unwrap();
        let BrowserResult::Cdp { result } = result else {
            panic!("expected CDP result");
        };
        assert_eq!(result["result"]["value"], object_marker());
        for expression in [
            "window.__proxyDeveloperResult",
            "[window.__pureProxyDeveloperResult]",
            "Object.create(window.__pureProxyDeveloperResult)",
        ] {
            let result = cdp(
                &mut lane,
                "Runtime.evaluate",
                json!({"expression": expression, "throwOnSideEffect": guarded}),
            )
            .unwrap();
            let BrowserResult::Cdp { result } = result else {
                panic!("expected CDP result");
            };
            assert!(result.get("exceptionDetails").is_some());
        }
        assert_eq!(lane.evaluate("window.__serializationEffects"), json!(0));
    }
}

pub fn run_completed_object_results_collectible(mut lane: Lane) {
    for (body, capacity) in [
        ("({ answer: 42 })", false),
        ("({ nested: { answer: 42 } })", false),
        ("['x'.repeat(300 * 1024)]", true),
        (
            "({ get text() { throw new Error('serialization failed'); } })",
            false,
        ),
    ] {
        let expression = format!(
            "(() => {{ const held = {body}; window.__completed = {{ ref: new WeakRef(held) }}; return held; }})()"
        );
        let result = evaluate(&mut lane, &expression);
        if capacity {
            assert_eq!(result, Err(BrowserFailure::Capacity));
        } else {
            result.unwrap();
        }
        assert!(collected(&mut lane, "__completed"));
    }
}

pub fn run_raw_command_ends_snapshot_handles(mut lane: Lane) {
    let (_, _, nodes) = lane.snapshot();
    let button = handle(&nodes, "button", "Submit");
    evaluate(&mut lane, "document.body.dataset.touched = '1'").unwrap();
    assert_eq!(
        lane.act(BrowserAction::Click { handle: button }),
        Err(BrowserFailure::StaleHandle)
    );
}

pub fn run_secrets_redacted_in_raw_result(mut lane: Lane) {
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    let value = evaluate(
        &mut lane,
        &format!("['password=hunter2-canary', 'Bearer {jwt}']"),
    )
    .unwrap();
    assert_eq!(value, json!(["password=[redacted]", "Bearer [redacted]"]));
    lane.assert_never_leaked(&["hunter2-canary", jwt]);
}

pub fn run_result_over_cap_and_bad_method(mut lane: Lane) {
    assert_eq!(
        evaluate(&mut lane, "'x'.repeat(300 * 1024)"),
        Err(BrowserFailure::Capacity)
    );
    assert_eq!(
        cdp(&mut lane, "Runtime.noSuchCommand", json!({})),
        Err(BrowserFailure::Unavailable)
    );
}

fn evaluate_past_its_timeout(lane: &mut Lane, group: &str, marker: &str) {
    let expression = format!(
        "new Promise((resolve, reject) => {{ \
         const held = {{ blob: new ArrayBuffer(1 << 20) }}; \
         window.{marker} = {{ ref: new WeakRef(held), \
         settle: (fail) => (fail ? reject(held) : resolve(held)) }}; }})"
    );
    let params = json!({"expression": expression, "objectGroup": group, "awaitPromise": true});
    assert_eq!(
        lane.capability.port_mut().transport.call(
            "Runtime.evaluate",
            &params.to_string(),
            65_536,
            Duration::from_millis(200),
        ),
        Err(BrowserFailure::OutcomeUnknown),
        "the caller stops waiting before the page answers"
    );
}

fn settle(lane: &mut Lane, marker: &str, fail: bool) {
    lane.evaluate(&format!(
        "window.{marker}.settle({fail}), window.{marker}.settle = null, true"
    ));
}

fn collected(lane: &mut Lane, marker: &str) -> bool {
    lane.capability
        .port_mut()
        .transport
        .observe(
            "HeapProfiler.collectGarbage",
            "{}",
            4096,
            Duration::from_secs(5),
        )
        .expect("collect garbage");
    lane.evaluate(&format!("window.{marker}.ref.deref() === undefined")) == json!(true)
}

fn wait_for_releases(lane: &mut Lane, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while lane.capability.port_mut().transport.completion_releases() < count {
        assert!(Instant::now() < deadline, "the late answer was released");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        lane.capability.port_mut().transport.completion_releases(),
        count
    );
}

pub fn run_late_evaluation_releases_objects(mut lane: Lane) {
    evaluate_past_its_timeout(&mut lane, "kept-by-test", "__kept");
    evaluate_past_its_timeout(&mut lane, DEVELOPER_OBJECT_GROUP, "__result");
    evaluate_past_its_timeout(&mut lane, DEVELOPER_OBJECT_GROUP, "__thrown");
    settle(&mut lane, "__kept", false);
    settle(&mut lane, "__result", false);
    wait_for_releases(&mut lane, 1);
    settle(&mut lane, "__thrown", true);
    wait_for_releases(&mut lane, 2);
    assert!(!collected(&mut lane, "__kept"));
    assert!(collected(&mut lane, "__result"));
    assert!(collected(&mut lane, "__thrown"));
}

pub fn run_closing_with_in_flight_evaluation_ends_promptly(mut lane: Lane) {
    evaluate_past_its_timeout(&mut lane, DEVELOPER_OBJECT_GROUP, "__pending");
    let started = Instant::now();
    drop(lane);
    assert!(started.elapsed() < Duration::from_secs(10));
}
