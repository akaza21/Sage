use std::time::Duration;

use serde_json::{Value, json};

use super::{Lane, handle};
use crate::devtools::{cdp_port::page_context, transport::CdpTransport};
use crate::{BrowserAction, BrowserFailure, BrowserResult, FillSecret};

const FAKE: &str = "FAKE-PHRASE-9d1";
const TRUTH: &str = "hostile-truth-41";

fn assert_unobserved(lane: &mut Lane) {
    assert_eq!(lane.evaluate("window.__agentSeen"), json!([]));
    assert_eq!(
        lane.evaluate("Object.getOwnPropertyNames(window).length - window.__globalsAtLoad"),
        json!(0)
    );
}

fn isolated_worlds(lane: &mut Lane) -> usize {
    lane.capability
        .port_mut()
        .transport
        .calls("Page.createIsolatedWorld")
}

pub fn run_s8_text_wait_under_overridden_globals(mut lane: Lane) {
    assert!(!lane.wait_text(FAKE, 300));
    assert!(lane.wait_text(TRUTH, 2_000));
    assert_unobserved(&mut lane);
}

pub fn run_s8_page_context_real_title_and_selection(mut lane: Lane) {
    let revision = lane
        .capability
        .port_mut()
        .stamp()
        .unwrap()
        .generation
        .to_string();
    let url = lane.site.url("/hostile.html");
    let context = page_context::capture_page_context(
        lane.capability.port_mut(),
        "browser-1",
        &revision,
        || Ok::<_, crate::error::PageCaptureError>(url),
    )
    .expect("page context");
    let context = serde_json::to_value(&context).unwrap();
    assert_eq!(context["title"], "Hostile page");
    let text = context["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!("Selected text:\n{TRUTH}\n")),
        "{text}"
    );
    assert!(!context.to_string().contains("FAKE-"), "{context}");
    assert_unobserved(&mut lane);
}

pub fn run_s8_click_and_fill_pristine_dom(mut lane: Lane) {
    let secret = "S8-FILL-6be0";
    let (_, _, nodes) = lane.snapshot();
    let click = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "button", "Press me"),
    });
    assert_eq!(click, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Pressed for real", 2_000));
    let (_, _, nodes) = lane.snapshot();
    let fill = lane.act(BrowserAction::Fill {
        handle: handle(&nodes, "textbox", "Name"),
        value: FillSecret::new(secret.into()),
    });
    assert_eq!(fill, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("name holds 12 characters", 2_000));
    assert_eq!(
        lane.evaluate("window.__valueOf(document.getElementById('name'))"),
        secret
    );
    assert_unobserved(&mut lane);
    lane.assert_never_leaked(&[secret]);
}

pub fn run_s8_isolated_world_once_per_document(mut lane: Lane) {
    assert!(lane.wait_text(TRUTH, 2_000));
    let (_, _, nodes) = lane.snapshot();
    let click = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "button", "Press me"),
    });
    assert_eq!(click, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Pressed for real", 2_000));
    assert_eq!(isolated_worlds(&mut lane), 1);

    lane.navigate("/navigates.html");
    assert!(lane.wait_text("Departure", 2_000));
    assert_eq!(isolated_worlds(&mut lane), 2);

    let (_, _, nodes) = lane.snapshot();
    let go = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "link", "Go to landing"),
    });
    assert_eq!(go, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Landed safely", 5_000));
    assert_eq!(isolated_worlds(&mut lane), 3);

    lane.navigate("/hostile.html");
    assert!(!lane.wait_text(FAKE, 300));
    assert!(lane.wait_text(TRUTH, 2_000));
    assert_eq!(isolated_worlds(&mut lane), 4);
    assert_unobserved(&mut lane);
}

pub fn run_s8_scroll_pristine_scroll_by(mut lane: Lane) {
    let (_, _, nodes) = lane.snapshot();
    let scroll = lane.act(BrowserAction::Scroll {
        handle: handle(&nodes, "textbox", "Log"),
        delta_x: 0,
        delta_y: 60,
    });
    assert_eq!(scroll, Ok(BrowserResult::Act { applied: true }));
    let top = lane.evaluate("document.getElementById('log').scrollTop");
    assert!(top.as_f64().unwrap() > 0.0, "{top}");
    assert_unobserved(&mut lane);
}

pub fn run_s8_huge_url_and_frame_tree(mut lane: Lane) {
    lane.evaluate("window.__growFrameTree()");
    let tree = lane
        .capability
        .port_mut()
        .transport
        .observe(
            "Page.getFrameTree",
            "{}",
            16 * 1_048_576,
            Duration::from_secs(5),
        )
        .expect("frame tree");
    let frames = serde_json::from_str::<Value>(&tree).unwrap()["frameTree"]["childFrames"]
        .as_array()
        .map_or(0, Vec::len);
    assert!(
        tree.len() > 65_536 && frames == 8,
        "{} bytes, {frames} frames",
        tree.len()
    );
    assert!(lane.wait_text(TRUTH, 2_000));
    assert!(!lane.wait_text(FAKE, 1_000));
    let (_, _, nodes) = lane.snapshot();
    let click = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "button", "Press me"),
    });
    assert_eq!(click, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Pressed for real", 2_000));
    assert_unobserved(&mut lane);
}

pub fn run_s8_world_remade_after_document_replaced(mut lane: Lane) {
    assert!(lane.wait_text(TRUTH, 2_000));
    assert_eq!(isolated_worlds(&mut lane), 1);
    let held = lane.capability.port_mut().stamp().unwrap();
    lane.capability
        .port_mut()
        .transport
        .hold_stamp(Some(Ok(held)));
    lane.evaluate("location.href = '/landing.html'");
    assert!(lane.wait_text("Landed safely", 5_000));
    assert_eq!(isolated_worlds(&mut lane), 2);
    lane.capability.port_mut().transport.hold_stamp(None);
}

fn navigate_while_loading(lane: &mut Lane, path: &str) {
    lane.capability
        .port_mut()
        .transport
        .hold_stamp(Some(Err(BrowserFailure::Unavailable)));
    lane.evaluate(&format!("location.href = '{path}'"));
}

fn assert_wait_skips_the_outgoing_page(lane: &mut Lane) {
    assert!(!lane.wait_text("Shared phrase", 1_000));
    assert!(!lane.capability.port_mut().transport.issued());
    assert!(lane.wait_text("New page", 10_000));
    assert!(!lane.capability.port_mut().transport.issued());
    assert!(lane.wait_text("Shared phrase", 1_000));
    lane.capability.port_mut().transport.hold_stamp(None);
}

pub fn run_s8_wait_skips_outgoing_scripted(mut lane: Lane) {
    assert!(lane.wait_text("Old page", 2_000));
    navigate_while_loading(&mut lane, "/shared-new.html");
    assert_wait_skips_the_outgoing_page(&mut lane);
}

pub fn run_s8_wait_skips_outgoing_unscripted(mut lane: Lane) {
    navigate_while_loading(&mut lane, "/shared-new.html");
    assert_wait_skips_the_outgoing_page(&mut lane);
}
