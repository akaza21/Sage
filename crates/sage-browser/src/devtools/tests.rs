use super::capability::{DevtoolsCapability, DevtoolsPort};
use super::diagnostics::DiagnosticRings;
use super::events::ingest;
use super::screenshot::{admit_jpeg, admit_png, capture_png_with_fallback};
use super::snapshot::{DocumentStamp, NativeNode};
use crate::{
    BrowserAction, BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest,
    BrowserResult, BrowserScope, ElementHandle, SnapshotNode, ViewportRegion, WaitCondition,
};
use sage_core::limits::BROWSER_LIMITS;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn suspended_diagnostics_drop_history_and_ignore_late_events() {
    let mut rings = DiagnosticRings::default();
    rings.push_console("log", "before sleep");
    rings.push_network("GET", "https://example.com", 200);
    rings.suspend();
    rings.push_console("log", "late event");
    rings.push_network("GET", "https://example.com/late", 200);
    assert!(rings.console(None, 10).unwrap().1.is_empty());
    assert!(rings.network(None, 10).unwrap().1.is_empty());
    let mut resumed = rings.resumed();
    resumed.push_console("log", "after wake");
    resumed.push_network("GET", "https://example.com/wake", 200);
    let (cursor, entries) = resumed.console(Some(1), 10).unwrap();
    assert_eq!(cursor, 2);
    assert_eq!(entries[0].text, "after wake");
    let (cursor, entries) = resumed.network(Some(1), 10).unwrap();
    assert_eq!(cursor, 2);
    assert_eq!(entries[0].url, "https://example.com/wake");
}

#[test]
fn diagnostic_ring_bounds_entries_and_rejects_a_lost_cursor() {
    let mut ring = DiagnosticRings::default();
    for index in 0..=BROWSER_LIMITS.diagnostic_entries {
        ring.push_console("log", &format!("entry-{index}"));
    }
    assert_eq!(ring.console(Some(0), 64), Err(BrowserFailure::Capacity));
    let (cursor, entries) = ring.console(Some(1), 64).unwrap();
    assert_eq!(entries.len(), BROWSER_LIMITS.diagnostic_entries);
    assert_eq!(cursor, BROWSER_LIMITS.diagnostic_entries as u64 + 1);
}

#[test]
fn cdp_network_events_keep_metadata_but_discard_cookies_and_bodies() {
    let rings = Arc::new(Mutex::new(DiagnosticRings::default()));
    ingest(
        &rings,
        "Network.requestWillBeSent",
        r#"{"request":{"method":"POST","url":"https://site.test/?token=private","headers":{"Cookie":"session=leak"},"postData":"body-secret"}}"#,
    );
    ingest(
        &rings,
        "Network.responseReceived",
        r#"{"response":{"url":"https://site.test/","status":200,"headers":{"Set-Cookie":"session=leak"},"body":"body-secret"}}"#,
    );
    let ring = rings.lock().unwrap();
    let (_, entries) = ring.network(None, 2).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].method, "POST");
    assert_eq!(entries[1].status, 200);
    let debug = format!("{ring:?}");
    for secret in ["private", "session=leak", "body-secret"] {
        assert!(!debug.contains(secret));
    }
}

#[test]
fn screenshots_over_the_cap_or_in_another_format_are_refused() {
    let jpeg = "/9j/AA==";
    let too_wide = BROWSER_LIMITS.screenshot_width + 1;
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+tmX8AAAAASUVORK5CYII=";
    let too_long = "A".repeat(BROWSER_LIMITS.screenshot_bytes + 1);
    assert_eq!(admit_jpeg(640, 480, jpeg), Ok(()));
    assert_eq!(
        admit_jpeg(too_wide, 480, jpeg),
        Err(BrowserFailure::Capacity)
    );
    assert_eq!(
        admit_jpeg(640, 480, pixel),
        Err(BrowserFailure::InvalidRequest)
    );
    assert_eq!(admit_png(pixel), Ok((1, 1)));
    assert_eq!(admit_png(jpeg), Err(BrowserFailure::InvalidRequest));
    assert_eq!(admit_png(&too_long), Err(BrowserFailure::Capacity));
}

#[test]
fn a_user_capture_over_the_cap_is_tried_at_three_scales() {
    let mut scales = Vec::new();
    let result = capture_png_with_fallback(|scale| {
        scales.push(scale);
        Err::<(), _>(BrowserFailure::Capacity)
    });
    assert_eq!(result, Err(BrowserFailure::Capacity));
    assert_eq!(scales, [1.0, 0.75, 0.5]);
}

fn scope() -> BrowserScope {
    BrowserScope {
        session_id: "session-1".into(),
        tab_id: 1,
    }
}

fn request(command: BrowserCommand) -> BrowserRequest {
    BrowserRequest {
        scope: scope(),
        command,
    }
}

fn snapshot<P: DevtoolsPort>(capability: &mut DevtoolsCapability<P>) -> Vec<SnapshotNode> {
    let result = capability.perform(&request(BrowserCommand::SnapshotPage {}));
    let Ok(BrowserResult::SnapshotPage { nodes, .. }) = result else {
        panic!("expected a snapshot: {result:?}")
    };
    nodes
}

fn click(handle: &ElementHandle) -> BrowserRequest {
    let handle = handle.clone();
    request(BrowserCommand::Act {
        action: BrowserAction::Click { handle },
    })
}

fn wait_for(text: &str, timeout_ms: u32) -> BrowserRequest {
    request(BrowserCommand::WaitFor {
        condition: WaitCondition::Text { text: text.into() },
        timeout_ms,
    })
}

#[derive(Clone, Default)]
struct FakePort {
    clicks: Arc<AtomicUsize>,
}

impl DevtoolsPort for FakePort {
    fn navigate(&mut self, url: &str) -> Result<(String, u64), BrowserFailure> {
        Ok((url.to_owned(), 8))
    }
    fn snapshot(&mut self) -> Result<(DocumentStamp, Vec<NativeNode>), BrowserFailure> {
        Ok((
            DocumentStamp {
                navigation_id: 7,
                generation: 1,
            },
            vec![NativeNode {
                backend_id: 10,
                depth: 1,
                role: "button".into(),
                name: "Continue token=private-value".into(),
            }],
        ))
    }
    fn act(
        &mut self,
        stamp: DocumentStamp,
        backend_id: u64,
        _action: &BrowserAction,
    ) -> Result<bool, BrowserFailure> {
        self.clicks.fetch_add(1, Ordering::SeqCst);
        Ok(stamp.navigation_id == 7 && backend_id == 10)
    }
    fn capture(&mut self, region: Option<ViewportRegion>) -> Result<BrowserResult, BrowserFailure> {
        let region = region.ok_or(BrowserFailure::InvalidRequest)?;
        let jpeg_base64 = "/9j/AA==";
        admit_jpeg(region.width, region.height, jpeg_base64)?;
        Ok(BrowserResult::Screenshot {
            width: region.width,
            height: region.height,
            jpeg_base64: jpeg_base64.into(),
        })
    }

    fn matches(
        &mut self,
        condition: &WaitCondition,
        _remaining: std::time::Duration,
    ) -> Result<bool, BrowserFailure> {
        Ok(matches!(condition, WaitCondition::Text { text } if text == "ready"))
    }
}

#[test]
fn every_admitted_command_goes_through_the_port_until_it_is_cancelled() {
    let mut capability = DevtoolsCapability::new(scope(), FakePort::default());
    let navigate = |url: &str| request(BrowserCommand::Navigate { url: url.into() });
    assert_eq!(
        capability.perform(&navigate("https://example.com/target")),
        Ok(BrowserResult::Navigate {
            url: "https://example.com/target".into(),
            navigation_epoch: 8,
        })
    );
    assert_eq!(
        capability.perform(&navigate("javascript:alert(1)")),
        Err(BrowserFailure::InvalidRequest)
    );
    let region = Some(ViewportRegion {
        x: 0,
        y: 0,
        width: 640,
        height: 480,
    });
    assert_eq!(
        capability.perform(&request(BrowserCommand::Screenshot { region })),
        Ok(BrowserResult::Screenshot {
            width: 640,
            height: 480,
            jpeg_base64: "/9j/AA==".into(),
        })
    );
    for (text, matched) in [("ready", true), ("never", false)] {
        assert_eq!(
            capability.perform(&wait_for(text, 100)),
            Ok(BrowserResult::WaitFor { matched })
        );
    }
    let diagnostics = capability.diagnostic_rings();
    diagnostics.lock().unwrap().push_console("log", "loaded");
    let read = request(BrowserCommand::ReadConsole {
        cursor: None,
        limit: 1,
    });
    let result = capability.perform(&read);
    assert!(
        matches!(&result, Ok(BrowserResult::ReadConsole { entries, .. }) if entries[0].text == "loaded"),
        "{result:?}"
    );
    capability.cancel();
    assert_eq!(capability.perform(&read), Err(BrowserFailure::Denied));
}

#[test]
fn a_handle_acts_only_in_its_own_tab_until_the_next_snapshot() {
    let port = FakePort::default();
    let mut first = DevtoolsCapability::new(scope(), port.clone());
    let nodes = snapshot(&mut first.clone());
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name, "Continue token=[redacted]");
    let old = &nodes[0].handle;
    assert_eq!(
        first.perform(&click(old)),
        Ok(BrowserResult::Act { applied: true })
    );

    let old = snapshot(&mut first)[0].handle.clone();
    snapshot(&mut first);
    let other_tab = snapshot(&mut DevtoolsCapability::new(scope(), port.clone()));
    for handle in [&old, &other_tab[0].handle] {
        assert_eq!(
            first.perform(&click(handle)),
            Err(BrowserFailure::StaleHandle)
        );
    }
    assert_eq!(port.clicks.load(Ordering::SeqCst), 1);
}

#[derive(Clone)]
struct StoppedWhileWaiting {
    probes: Arc<Mutex<u32>>,
    stop_after: u32,
}

impl DevtoolsPort for StoppedWhileWaiting {
    fn snapshot(&mut self) -> Result<(DocumentStamp, Vec<NativeNode>), BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn matches(
        &mut self,
        _: &WaitCondition,
        _: std::time::Duration,
    ) -> Result<bool, BrowserFailure> {
        *self.probes.lock().unwrap() += 1;
        Ok(false)
    }
    fn stopped(&self) -> bool {
        *self.probes.lock().unwrap() >= self.stop_after
    }
}

#[test]
fn a_wait_stops_probing_the_page_once_the_user_stops_or_takes_over() {
    let probes = Arc::new(Mutex::new(0));
    let mut capability = DevtoolsCapability::new(
        scope(),
        StoppedWhileWaiting {
            probes: probes.clone(),
            stop_after: 2,
        },
    );
    let started = std::time::Instant::now();
    let wait = capability.perform(&wait_for("ready", 5_000));
    assert_eq!(wait, Err(BrowserFailure::Denied));
    assert_eq!(*probes.lock().unwrap(), 2);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

mod developer_objects;
mod mutation_outcomes;
