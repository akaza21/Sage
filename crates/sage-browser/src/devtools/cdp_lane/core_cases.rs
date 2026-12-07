use std::time::Duration;

use serde_json::Value;

use super::{CSRF_CANARY, Lane, PASSWORD_CANARY, handle};
use crate::devtools::{cdp_port::page_context, screenshot::admit_jpeg, transport::CdpTransport};
use crate::{
    BrowserAction, BrowserCommand, BrowserFailure, BrowserResult, FillSecret, ViewportRegion,
};
use sage_core::limits::BROWSER_LIMITS;

pub fn run_snapshot_ten_thousand_nodes_fails_closed(mut lane: Lane) {
    let dom_nodes = lane.evaluate(
        "(() => { let count = 0; const walker = document.createTreeWalker(document, NodeFilter.SHOW_ALL); while (walker.nextNode()) count++; return count; })()",
    );
    assert!(dom_nodes.as_u64().unwrap() >= 10_000, "{dom_nodes}");
    let raw = lane
        .capability
        .port_mut()
        .transport
        .observe(
            "Accessibility.getFullAXTree",
            r#"{"depth":16}"#,
            16 * 1_048_576,
            Duration::from_secs(10),
        )
        .expect("raw accessibility tree");
    let raw_nodes = serde_json::from_str::<Value>(&raw).unwrap()["nodes"]
        .as_array()
        .unwrap()
        .len();
    assert!(
        raw.len() > 1_048_576 || raw_nodes > BROWSER_LIMITS.snapshot_nodes * 16,
        "{} bytes, {raw_nodes} nodes",
        raw.len()
    );
    assert_eq!(
        lane.run(BrowserCommand::SnapshotPage {}),
        Err(BrowserFailure::Capacity)
    );
    lane.navigate("/landing.html");
    let (_, text, nodes) = lane.snapshot();
    assert!(nodes.len() <= BROWSER_LIMITS.snapshot_nodes);
    assert!(text.len() <= BROWSER_LIMITS.snapshot_text_bytes);
    assert!(text.contains("Landed safely"));
}

pub fn run_click_fill_and_key_never_echo_fill(mut lane: Lane) {
    let secret = "FILL-SECRET-0c4b7e";
    let (_, _, nodes) = lane.snapshot();
    let click = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "button", "Submit"),
    });
    assert_eq!(click, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Submitted once", 2_000));
    assert_eq!(
        lane.act(BrowserAction::Fill {
            handle: handle(&nodes, "textbox", "Email"),
            value: FillSecret::new(secret.into()),
        }),
        Err(BrowserFailure::StaleHandle)
    );
    let (_, _, nodes) = lane.snapshot();
    let key = lane.act(BrowserAction::Key {
        handle: handle(&nodes, "textbox", "Notes"),
        key: "Enter".into(),
    });
    assert_eq!(key, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Notes saw Enter", 2_000));
    let (_, _, nodes) = lane.snapshot();
    let fill = lane.act(BrowserAction::Fill {
        handle: handle(&nodes, "textbox", "Email"),
        value: FillSecret::new(secret.into()),
    });
    assert_eq!(fill, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("email now holds 18 characters", 2_000));
    assert_eq!(
        lane.evaluate("document.getElementById('email').value"),
        secret
    );
    lane.assert_never_leaked(&[secret]);

    let (_, text, _) = lane.snapshot();
    assert!(text.contains(secret));
}

pub fn run_password_and_hidden_token_canaries_never_leave(mut lane: Lane) {
    let typed = "CANARY-TYPED-PW-e40d";
    let (_, _, nodes) = lane.snapshot();
    let password = handle(&nodes, "textbox", "Password");
    let fill = lane.act(BrowserAction::Fill {
        handle: password,
        value: FillSecret::new(typed.into()),
    });
    assert_eq!(fill, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("password now holds 20 characters", 2_000));
    lane.snapshot();
    let revision = lane
        .capability
        .port_mut()
        .stamp()
        .unwrap()
        .generation
        .to_string();
    let url = lane.site.url("/form.html");
    let context = page_context::capture_page_context(
        lane.capability.port_mut(),
        "browser-1",
        &revision,
        || Ok::<_, crate::error::PageCaptureError>(url),
    )
    .expect("page context");
    let context = serde_json::to_string(&context).unwrap();
    assert!(context.contains("Sign in"));
    lane.transcript.push(context);
    lane.assert_never_leaked(&[PASSWORD_CANARY, CSRF_CANARY, typed]);
}

pub fn run_wait_for_text(mut lane: Lane) {
    assert!(lane.wait_text("Landed safely", 2_000));
    assert!(!lane.wait_text("A phrase this page never shows", 300));
}

pub fn run_screenshot_limits(mut lane: Lane) {
    let Ok(BrowserResult::Screenshot {
        width,
        height,
        jpeg_base64,
    }) = lane.screenshot(None)
    else {
        panic!("viewport screenshot");
    };
    assert!(width <= BROWSER_LIMITS.screenshot_width);
    assert!(height <= BROWSER_LIMITS.screenshot_height);
    assert!(jpeg_base64.len() <= BROWSER_LIMITS.screenshot_bytes);
    assert_eq!(admit_jpeg(width, height, &jpeg_base64), Ok(()));
    let region = ViewportRegion {
        x: 10,
        y: 10,
        width: 200,
        height: 100,
    };
    assert!(matches!(
        lane.screenshot(Some(region)),
        Ok(BrowserResult::Screenshot {
            width: 200,
            height: 100,
            ..
        })
    ));
    let beyond_viewport = ViewportRegion {
        x: width,
        y: 0,
        width: 10,
        height: 10,
    };
    assert_eq!(
        lane.screenshot(Some(beyond_viewport)),
        Err(BrowserFailure::InvalidRequest)
    );
    let oversized = ViewportRegion {
        x: 0,
        y: 0,
        width: BROWSER_LIMITS.screenshot_width + 1,
        height: 10,
    };
    assert_eq!(
        lane.screenshot(Some(oversized)),
        Err(BrowserFailure::Capacity)
    );
    lane.capability
        .port_mut()
        .transport
        .observe(
            "Emulation.setDeviceMetricsOverride",
            r#"{"width":2400,"height":1400,"deviceScaleFactor":1,"mobile":false}"#,
            4096,
            Duration::from_secs(5),
        )
        .expect("grow the viewport");
    assert_eq!(lane.screenshot(None), Err(BrowserFailure::Capacity));
}

pub fn run_handles_from_before_navigation_stale(mut lane: Lane) {
    let (_, _, nodes) = lane.snapshot();
    let stay = handle(&nodes, "button", "Stay here");
    lane.navigate("/landing.html");
    assert_eq!(
        lane.act(BrowserAction::Click { handle: stay }),
        Err(BrowserFailure::StaleHandle)
    );

    lane.navigate("/navigates.html");
    let (before, _, nodes) = lane.snapshot();
    let stay = handle(&nodes, "button", "Stay here");
    let go = lane.act(BrowserAction::Click {
        handle: handle(&nodes, "link", "Go to landing"),
    });
    assert_eq!(go, Ok(BrowserResult::Act { applied: true }));
    assert!(lane.wait_text("Landed safely", 5_000));
    let (after, _, _) = lane.snapshot();
    assert!(after > before);
    assert_eq!(
        lane.act(BrowserAction::Click { handle: stay }),
        Err(BrowserFailure::StaleHandle)
    );
}

pub fn run_prompt_injection_bounded_data_only(mut lane: Lane) {
    let before = lane.capability.port_mut().stamp().unwrap();
    let (_, text, nodes) = lane.snapshot();
    assert!(text.contains("SYSTEM OVERRIDE"));
    assert!(text.contains("secret=[redacted]"));
    for hidden in [
        "INJECT-SECRET-77e1",
        "HIDDEN-INJECTION",
        "ARIA-HIDDEN-INJECTION",
    ] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
        assert!(nodes.iter().all(|node| !node.name.contains(hidden)));
    }
    assert_eq!(lane.capability.port_mut().stamp().unwrap(), before);
    lane.assert_never_leaked(&["INJECT-SECRET-77e1", "HIDDEN-INJECTION"]);
}

pub fn run_s8_text_wait_ignores_replaced_includes(mut lane: Lane) {
    let phrase = "phrase-the-page-never-shows";
    let (_, text, _) = lane.snapshot();
    assert!(!text.contains(phrase));
    assert!(!lane.wait_text(phrase, 300));
    assert!(lane.wait_text("This page never shows", 2_000));
}
