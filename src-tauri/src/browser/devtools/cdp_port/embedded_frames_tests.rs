use std::{collections::HashMap, sync::Mutex, time::Duration};

use serde_json::{Value, json};

use crate::{
    acp::browser::{
        BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest, BrowserResult,
        BrowserScope,
    },
    browser::devtools::{
        capability::DevtoolsCapability,
        cdp_port::{
            CdpPort,
            embedded_frames::{MAX_EMBEDDED_FRAMES, VISIBLE_TEXT_SCRIPT},
            page_context::capture_page_context,
        },
        snapshot::DocumentStamp,
        transport::{CdpTransport, OopifSession, Settled},
    },
};
use sage_core::limits::BROWSER_LIMITS;

#[derive(Clone)]
enum OopifOutcome {
    Text(String),
    Unavailable,
    JsException,
}

struct OopifTestTransport {
    stamp: DocumentStamp,
    main_ax_capacity: bool,
    main_ax_nodes: Value,
    fallback_text: String,
    active_oopifs: Vec<OopifSession>,
    probed_oopifs: Result<Vec<OopifSession>, BrowserFailure>,
    oopif_outcomes: HashMap<String, OopifOutcome>,
    annotating: bool,
    probed: Mutex<bool>,
    finished_probe: Mutex<bool>,
    evaluated_sessions: Mutex<Vec<String>>,
    last_main_eval: Mutex<Option<String>>,
}

impl OopifTestTransport {
    fn claude_artifact_doc(oopif_text: &str) -> Self {
        let mut oopif_outcomes = HashMap::new();
        oopif_outcomes.insert(
            "sess-artifact".into(),
            OopifOutcome::Text(oopif_text.to_owned()),
        );
        Self {
            stamp: DocumentStamp {
                navigation_id: 11,
                generation: 4,
            },
            main_ax_capacity: false,
            main_ax_nodes: json!({
                "nodes": [
                    {"nodeId": "root", "role": {"value": "RootWebArea"}, "childIds": ["n1", "n2", "n3"]},
                    {"nodeId": "n1", "backendDOMNodeId": 101, "role": {"value": "link"}, "name": {"value": "Home"}},
                    {"nodeId": "n2", "backendDOMNodeId": 102, "role": {"value": "button"}, "name": {"value": "Ask Claude"}},
                    {"nodeId": "n3", "backendDOMNodeId": 103, "role": {"value": "button"}, "name": {"value": "Share"}}
                ]
            }),
            fallback_text: String::new(),
            active_oopifs: Vec::new(),
            probed_oopifs: Ok(vec![OopifSession {
                session_id: "sess-artifact".into(),
                target_id: "frame-artifact".into(),
                parent_session_id: None,
            }]),
            oopif_outcomes,
            annotating: false,
            probed: Mutex::new(false),
            finished_probe: Mutex::new(false),
            evaluated_sessions: Mutex::new(Vec::new()),
            last_main_eval: Mutex::new(None),
        }
    }
}

impl CdpTransport for OopifTestTransport {
    fn call(
        &self,
        method: &str,
        _params: &str,
        _max_result_bytes: usize,
        _timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        match method {
            "Accessibility.getFullAXTree" if self.main_ax_capacity => Err(BrowserFailure::Capacity),
            "Accessibility.getFullAXTree" => Ok(self.main_ax_nodes.to_string()),
            _ => Err(BrowserFailure::Unavailable),
        }
    }

    fn observe(
        &self,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        self.observe_session(None, method, params, max_result_bytes, timeout)
    }

    fn observe_session(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: &str,
        _max_result_bytes: usize,
        _timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        let parsed: Value = serde_json::from_str(params).unwrap();
        match (session_id, method) {
            (None, "Target.getTargetInfo") => {
                Ok(json!({"targetInfo": {"targetId": "main"}}).to_string())
            }
            (None, "Page.createIsolatedWorld") => Ok(json!({"executionContextId": 10}).to_string()),
            (None, "Runtime.evaluate") => {
                let expr = parsed["expression"].as_str().unwrap_or("");
                if expr.contains("document.title") {
                    Ok(json!({
                        "result": {
                            "value": {
                                "title": "Claude Doc",
                                "selection": "",
                            }
                        }
                    })
                    .to_string())
                } else {
                    *self.last_main_eval.lock().unwrap() = Some(expr.to_owned());
                    Ok(json!({"result": {"value": self.fallback_text}}).to_string())
                }
            }
            (Some(sid), "Page.createIsolatedWorld") => match self.oopif_outcomes.get(sid) {
                Some(OopifOutcome::Unavailable) => Err(BrowserFailure::Unavailable),
                Some(_) => Ok(json!({"executionContextId": 42}).to_string()),
                None => Err(BrowserFailure::Unavailable),
            },
            (Some(sid), "Runtime.evaluate") => {
                self.evaluated_sessions.lock().unwrap().push(sid.to_owned());
                match self.oopif_outcomes.get(sid) {
                    Some(OopifOutcome::Text(text)) => {
                        Ok(json!({"result": {"value": text}}).to_string())
                    }
                    Some(OopifOutcome::JsException) => {
                        Ok(json!({"exceptionDetails": {"text": "Uncaught Error"}}).to_string())
                    }
                    Some(OopifOutcome::Unavailable) | None => Err(BrowserFailure::Unavailable),
                }
            }
            _ => Err(BrowserFailure::Unavailable),
        }
    }

    fn oopif_sessions(&self) -> Vec<OopifSession> {
        self.active_oopifs.clone()
    }

    fn probe_oopifs(&self, _timeout: Duration) -> Result<Vec<OopifSession>, BrowserFailure> {
        *self.probed.lock().unwrap() = true;
        self.probed_oopifs.clone()
    }

    fn finish_oopif_probe(&self, _sessions: &[OopifSession], _timeout: Duration) {
        *self.finished_probe.lock().unwrap() = true;
    }

    fn annotating(&self) -> bool {
        self.annotating
    }

    fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
        Ok(self.stamp)
    }

    fn issued(&self) -> bool {
        true
    }

    fn settled(&self, _: DocumentStamp) -> Result<Option<Settled>, BrowserFailure> {
        unreachable!()
    }
}

#[test]
fn cross_origin_oopif_doc_text_is_captured_and_redacted_in_snapshot_and_page_context() {
    let artifact_body = "Q4 Roadmap\n| Owner | Milestone |\n| Priya | Ship OOPIF |\nAuthorization: Bearer topsecret_artifact_token_9876543210";

    // 1. Verify snapshotPage captures OOPIF text, redacts secrets, and keeps nodes main-frame-only.
    let scope = BrowserScope {
        session_id: "session-1".into(),
        tab_id: 5,
    };
    let mut cap = DevtoolsCapability::new(
        scope.clone(),
        CdpPort::new(OopifTestTransport::claude_artifact_doc(artifact_body)),
    );
    let result = cap
        .perform(&BrowserRequest {
            scope,
            command: BrowserCommand::SnapshotPage {},
        })
        .expect("snapshotPage should succeed");
    let BrowserResult::SnapshotPage { text, nodes, .. } = result else {
        panic!("expected SnapshotPage result");
    };
    assert!(text.contains("Home"));
    assert!(text.contains("Ask Claude"));
    assert!(text.contains("[Embedded frame]\n"));
    assert!(text.contains("Q4 Roadmap"));
    assert!(text.contains("Ship OOPIF"));
    assert!(!text.contains("topsecret_artifact_token_9876543210"));
    assert!(text.contains("[redacted]"));
    assert!(text.len() <= BROWSER_LIMITS.snapshot_text_bytes);
    // Nodes must contain ONLY the 3 main-frame AX nodes — zero child-frame backendDOMNodeIds.
    assert_eq!(nodes.len(), 3);
    assert_eq!(
        nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        vec!["Home", "Ask Claude", "Share"]
    );
    assert!(*cap.port_mut().transport.probed.lock().unwrap());
    assert!(*cap.port_mut().transport.finished_probe.lock().unwrap());

    // 2. Verify capture_page_context also captures and redacts the same OOPIF text within 4096 bytes.
    let mut port = CdpPort::new(OopifTestTransport::claude_artifact_doc(artifact_body));
    let ctx = capture_page_context(&mut port, "browser-5", "4", || {
        Ok("https://claude.ai/chat/doc-1".into())
    })
    .expect("capture_page_context should succeed");
    assert!(ctx.text().contains("Page accessibility text:\n"));
    assert!(ctx.text().contains("Ask Claude"));
    assert!(ctx.text().contains("[Embedded frame]\n"));
    assert!(ctx.text().contains("Q4 Roadmap"));
    assert!(!ctx.text().contains("topsecret_artifact_token_9876543210"));
    assert!(ctx.text().contains("[redacted]"));
    assert!(ctx.text().len() <= 4096);
    assert!(*port.transport.probed.lock().unwrap());
    assert!(*port.transport.finished_probe.lock().unwrap());
}

#[test]
fn same_origin_iframe_text_is_captured_in_fallback_visible_text_path() {
    // Verify the shared DOM walker does not skip IFRAME in SKIP and explicitly
    // walks bounded same-origin iframes while preserving sensitive-field exclusions.
    let skip_line = VISIBLE_TEXT_SCRIPT
        .lines()
        .find(|line| line.contains("const SKIP ="))
        .expect("SKIP set defined");
    assert!(!skip_line.contains("\"IFRAME\""));
    assert!(VISIBLE_TEXT_SCRIPT.contains("if (tag === \"IFRAME\")"));
    assert!(VISIBLE_TEXT_SCRIPT.contains("node.contentDocument"));
    assert!(VISIBLE_TEXT_SCRIPT.contains("MAX_IFRAMES = 4"));
    assert!(VISIBLE_TEXT_SCRIPT.contains("MAX_IFRAME_DEPTH = 2"));
    assert!(VISIBLE_TEXT_SCRIPT.contains("aria-hidden"));
    assert!(VISIBLE_TEXT_SCRIPT.contains("password"));

    let mut transport = OopifTestTransport::claude_artifact_doc("");
    transport.main_ax_capacity = true;
    transport.probed_oopifs = Ok(Vec::new());
    transport.fallback_text =
        "Outer heading\nSame-origin iframe table cell\nAuthorization: Bearer iframe_secret_123456"
            .into();

    let scope = BrowserScope {
        session_id: "session-1".into(),
        tab_id: 5,
    };
    let mut cap = DevtoolsCapability::new(scope.clone(), CdpPort::new(transport));
    let BrowserResult::SnapshotPage { text, nodes, .. } = cap
        .perform(&BrowserRequest {
            scope,
            command: BrowserCommand::SnapshotPage {},
        })
        .expect("capacity AX tree should fall back cleanly in snapshotPage")
    else {
        panic!("expected SnapshotPage");
    };
    assert!(nodes.is_empty());
    assert!(text.contains("Outer heading"));
    assert!(text.contains("Same-origin iframe table cell"));
    assert!(!text.contains("iframe_secret_123456"));
    assert!(text.contains("[redacted]"));
    assert_eq!(
        cap.port_mut()
            .transport
            .last_main_eval
            .lock()
            .unwrap()
            .as_deref(),
        Some(VISIBLE_TEXT_SCRIPT)
    );
}

#[test]
fn unavailable_oopif_probe_or_child_session_degrades_gracefully() {
    // Case A: probe_oopifs fails -> main-frame snapshot still succeeds.
    let mut transport = OopifTestTransport::claude_artifact_doc("unused");
    transport.probed_oopifs = Err(BrowserFailure::Unavailable);
    let scope = BrowserScope {
        session_id: "session-1".into(),
        tab_id: 5,
    };
    let mut cap = DevtoolsCapability::new(scope.clone(), CdpPort::new(transport));
    let BrowserResult::SnapshotPage { text, nodes, .. } = cap
        .perform(&BrowserRequest {
            scope: scope.clone(),
            command: BrowserCommand::SnapshotPage {},
        })
        .expect("probe failure must not fail main-frame snapshot")
    else {
        panic!("expected SnapshotPage");
    };
    assert!(text.contains("Ask Claude"));
    assert_eq!(nodes.len(), 3);

    // Case B: first OOPIF returns Unavailable, second throws JS exception, third succeeds.
    let mut transport = OopifTestTransport::claude_artifact_doc("unused");
    transport.probed_oopifs = Ok(vec![
        OopifSession {
            session_id: "sess-bad".into(),
            target_id: "f-bad".into(),
            parent_session_id: None,
        },
        OopifSession {
            session_id: "sess-exc".into(),
            target_id: "f-exc".into(),
            parent_session_id: None,
        },
        OopifSession {
            session_id: "sess-good".into(),
            target_id: "f-good".into(),
            parent_session_id: None,
        },
    ]);
    transport.oopif_outcomes.clear();
    transport
        .oopif_outcomes
        .insert("sess-bad".into(), OopifOutcome::Unavailable);
    transport
        .oopif_outcomes
        .insert("sess-exc".into(), OopifOutcome::JsException);
    transport.oopif_outcomes.insert(
        "sess-good".into(),
        OopifOutcome::Text("Healthy artifact section".into()),
    );
    let mut cap = DevtoolsCapability::new(scope.clone(), CdpPort::new(transport));
    let BrowserResult::SnapshotPage { text, .. } = cap
        .perform(&BrowserRequest {
            scope,
            command: BrowserCommand::SnapshotPage {},
        })
        .expect("partial OOPIF failure must keep healthy frame")
    else {
        panic!("expected SnapshotPage");
    };
    assert!(text.contains("Ask Claude"));
    assert!(text.contains("Healthy artifact section"));
    assert!(*cap.port_mut().transport.finished_probe.lock().unwrap());
}

#[test]
fn huge_oopif_and_many_frames_strictly_respect_frame_and_byte_caps() {
    let huge_chunk = "🚀 Embedded artifact text ".repeat(3_000);
    let mut transport = OopifTestTransport::claude_artifact_doc("unused");
    let mut sessions = Vec::new();
    transport.oopif_outcomes.clear();
    for idx in 0..(MAX_EMBEDDED_FRAMES + 4) {
        let sid = format!("sess-{idx}");
        sessions.push(OopifSession {
            session_id: sid.clone(),
            target_id: format!("frame-{idx}"),
            parent_session_id: None,
        });
        transport.oopif_outcomes.insert(
            sid,
            OopifOutcome::Text(format!("Frame {idx}: {huge_chunk}")),
        );
    }
    // Use active_oopifs with annotating=true to also verify Annotate sessions are
    // reused without calling finish_oopif_probe.
    transport.annotating = true;
    transport.active_oopifs = sessions;

    let scope = BrowserScope {
        session_id: "session-1".into(),
        tab_id: 5,
    };
    let mut cap = DevtoolsCapability::new(scope.clone(), CdpPort::new(transport));
    let BrowserResult::SnapshotPage { text, .. } = cap
        .perform(&BrowserRequest {
            scope,
            command: BrowserCommand::SnapshotPage {},
        })
        .expect("oversized OOPIF content must truncate cleanly")
    else {
        panic!("expected SnapshotPage");
    };
    assert!(text.len() <= BROWSER_LIMITS.snapshot_text_bytes);
    assert!(text.contains("Frame 0:"));
    assert!(
        cap.port_mut()
            .transport
            .evaluated_sessions
            .lock()
            .unwrap()
            .len()
            <= MAX_EMBEDDED_FRAMES
    );
    assert!(!*cap.port_mut().transport.probed.lock().unwrap());
    assert!(!*cap.port_mut().transport.finished_probe.lock().unwrap());

    // Verify capture_page_context stays <= 4096 bytes even with huge main + huge OOPIF text.
    let mut ctx_transport = OopifTestTransport::claude_artifact_doc(&huge_chunk);
    ctx_transport.main_ax_capacity = true;
    ctx_transport.fallback_text = "Main body ".repeat(1_000);
    let mut port = CdpPort::new(ctx_transport);
    let ctx = capture_page_context(&mut port, "browser-5", "4", || {
        Ok("https://claude.ai/chat/doc-1".into())
    })
    .expect("capture_page_context must cap huge main + huge OOPIF cleanly");
    assert!(ctx.text().len() <= 4096);
    assert!(ctx.text().contains("Main body"));
    assert!(ctx.text().contains("[Embedded frame]\n"));
}
