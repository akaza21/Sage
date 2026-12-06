use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Lane;
use crate::devtools::transport::CdpTransport;

const TIMEOUT: Duration = Duration::from_secs(5);

pub fn cdp(lane: &mut Lane, method: &str, params: Value) -> Value {
    let result = lane
        .capability
        .port_mut()
        .transport
        .observe(method, &params.to_string(), 4 * 1_048_576, TIMEOUT)
        .unwrap_or_else(|error| panic!("{method}: {error:?}"));
    serde_json::from_str(&result).expect("CDP result")
}

pub fn watch_main_world(lane: &mut Lane) {
    lane.evaluate(
        "window.__mutations = 0; new MutationObserver((records) => { window.__mutations += records.length; }).observe(document, { subtree: true, childList: true, attributes: true, characterData: true }); window.__globalsAtLoad = Object.getOwnPropertyNames(window).length; true",
    );
}

pub fn assert_main_world_untouched(lane: &mut Lane) {
    assert_eq!(lane.evaluate("window.__mutations"), json!(0));
    assert_eq!(
        lane.evaluate("Object.getOwnPropertyNames(window).length - window.__globalsAtLoad"),
        json!(0)
    );
    assert_eq!(lane.evaluate("window.__agentSeen"), json!([]));
}

pub fn press_button(lane: &mut Lane) -> (u64, u64, f64, f64) {
    let root = cdp(lane, "DOM.getDocument", json!({"depth": 0}));
    let node = cdp(
        lane,
        "DOM.querySelector",
        json!({"nodeId": root["root"]["nodeId"], "selector": "#press"}),
    )["nodeId"]
        .as_u64()
        .expect("button node");
    let described = cdp(lane, "DOM.describeNode", json!({"nodeId": node}));
    let backend = described["node"]["backendNodeId"].as_u64().unwrap();
    let quad = cdp(lane, "DOM.getBoxModel", json!({"nodeId": node}))["model"]["border"].clone();
    let corner = |index: usize| quad[index].as_f64().unwrap();
    (
        node,
        backend,
        (corner(0) + corner(4)) / 2.0,
        (corner(1) + corner(5)) / 2.0,
    )
}

pub fn mouse(lane: &mut Lane, kind: &str, x: f64, y: f64) {
    let mut params = json!({"type": kind, "x": x, "y": y});
    if kind != "mouseMoved" {
        params["button"] = "left".into();
        params["clickCount"] = 1.into();
    }
    cdp(lane, "Input.dispatchMouseEvent", params);
}

pub fn capture(lane: &mut Lane) -> String {
    cdp(lane, "Page.captureScreenshot", json!({"format": "png"}))["data"]
        .as_str()
        .unwrap()
        .to_owned()
}

pub fn overlay_event(lane: &mut Lane, method: &str) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let events = lane.capability.port_mut().transport.take_overlay_events();
        if let Some(event) = events.into_iter().find(|event| event["method"] == method) {
            return Some(event["params"].clone());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}
