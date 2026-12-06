use serde_json::json;

use super::{
    Lane,
    annotate_helpers::{assert_main_world_untouched, capture, cdp, watch_main_world},
    handle,
};
use crate::devtools::cdp_port::highlight::{self, CLEAR};
use sage_acp_service::browser::{BrowserAction, BrowserResult};

fn button(lane: &mut Lane) -> u64 {
    let root = cdp(lane, "DOM.getDocument", json!({"depth": 0}))["root"]["nodeId"].clone();
    let node = cdp(
        lane,
        "DOM.querySelector",
        json!({"nodeId": root, "selector": "button"}),
    )["nodeId"]
        .clone();
    cdp(lane, "DOM.describeNode", json!({"nodeId": node}))["node"]["backendNodeId"]
        .as_u64()
        .unwrap()
}

pub fn run_marker_outline_and_clear(mut lane: Lane) {
    watch_main_world(&mut lane);
    let plain = capture(&mut lane);
    let backend = button(&mut lane);
    let port = lane.capability.port_mut();
    let stamp = port.stamp().unwrap();
    assert!(highlight::mark(port, stamp, backend));
    let marked = capture(&mut lane);
    assert_ne!(marked, plain, "the marker outlines its target");

    let [(hide_highlight, _), (hide_cursor, _)] = CLEAR;
    cdp(&mut lane, hide_highlight, json!({}));
    let cursor_only = capture(&mut lane);
    assert_ne!(cursor_only, plain, "the cursor dot is drawn on its own");
    assert_ne!(cursor_only, marked);
    cdp(&mut lane, hide_cursor, json!({}));
    assert_eq!(capture(&mut lane), plain, "clearing restores the page");

    let port = lane.capability.port_mut();
    assert!(highlight::mark(port, stamp, backend));
    assert!(matches!(
        lane.screenshot(None),
        Ok(BrowserResult::Screenshot { .. })
    ));
    assert_eq!(capture(&mut lane), plain, "a capture leaves no marker");
    assert_main_world_untouched(&mut lane);
}

pub fn run_agent_act_clears_overlay(mut lane: Lane) {
    watch_main_world(&mut lane);
    let plain = capture(&mut lane);
    let (_, _, nodes) = lane.snapshot();
    let scroll = lane.act(BrowserAction::Scroll {
        handle: handle(&nodes, "button", "Press me"),
        delta_x: 0,
        delta_y: 0,
    });
    assert_eq!(scroll, Ok(BrowserResult::Act { applied: true }));
    let transport = &lane.capability.port_mut().transport;
    assert_eq!(
        transport.calls("Overlay.highlightNode"),
        1,
        "the act was marked"
    );
    assert_eq!(transport.calls("Overlay.disable"), 1);
    assert_eq!(transport.calls("DOM.disable"), 1);
    assert_eq!(capture(&mut lane), plain, "the act's marker is gone");
    assert_main_world_untouched(&mut lane);
}
