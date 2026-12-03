//! Cross-origin `<iframe>` (OOPIF) CDP session helpers for Browser Annotate:
//! maps OOPIF-local element/selection coordinates into top-page coordinates via
//! the ancestor `DOM.getFrameOwner` -> `DOM.getBoxModel` chain and coordinates
//! inspect-mode lifecycle across flattened child sessions.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    acp::browser::BrowserFailure,
    browser::{
        annotate::element::{PageElement, Viewport},
        devtools::transport::OopifSession,
    },
};

use super::{
    CdpPort, CdpTransport,
    select::{ELEMENT_BYTES, READ_ELEMENT},
    text_selection::{READ_SELECTION, SelectionProbe},
    world::left,
};

const MAX_CHAIN_DEPTH: usize = 4;
const RESULT_BYTES: usize = 4096;
const BOX_MODEL_BYTES: usize = 16_384;
const WORLD_NAME: &str = "sage-agent";

const READ_TOP_META: &str = r#"(() => {
  const vv = visualViewport;
  return {
    title: (document.title || '').slice(0, 1024),
    viewport: {
      x: vv.pageLeft,
      y: vv.pageTop,
      width: innerWidth / vv.scale,
      height: innerHeight / vv.scale,
      clientWidth: vv.width,
      clientHeight: vv.height,
      scale: devicePixelRatio * vv.scale,
    },
  };
})()"#;

#[derive(Deserialize)]
struct TopFrameMeta {
    title: String,
    viewport: Viewport,
}

/// Returns `[(parent_session_id, target_id), ...]` walking outward from
/// `session_id` toward the main page target, bounded to `MAX_CHAIN_DEPTH`.
pub(crate) fn oopif_chain(
    sessions: &[OopifSession],
    session_id: &str,
) -> Vec<(Option<String>, String)> {
    let mut chain = Vec::new();
    let mut current = session_id;
    let mut seen = Vec::new();
    for _ in 0..MAX_CHAIN_DEPTH {
        if seen.contains(&current) {
            break;
        }
        seen.push(current);
        let Some(entry) = sessions.iter().find(|item| item.session_id == current) else {
            break;
        };
        chain.push((entry.parent_session_id.clone(), entry.target_id.clone()));
        match entry.parent_session_id.as_deref() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    chain
}

pub(crate) fn content_origin(box_model: &Value) -> Option<(f64, f64)> {
    let quad = box_model["model"]["content"]
        .as_array()
        .or_else(|| box_model["model"]["border"].as_array())?;
    if quad.len() != 8 {
        return None;
    }
    let xs = quad
        .iter()
        .step_by(2)
        .map(Value::as_f64)
        .collect::<Option<Vec<_>>>()?;
    let ys = quad
        .iter()
        .skip(1)
        .step_by(2)
        .map(Value::as_f64)
        .collect::<Option<Vec<_>>>()?;
    let left = xs.into_iter().fold(f64::INFINITY, f64::min);
    let top = ys.into_iter().fold(f64::INFINITY, f64::min);
    (left.is_finite() && top.is_finite()).then_some((left, top))
}

impl<T: CdpTransport> CdpPort<T> {
    pub(super) fn read_session(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        max_bytes: usize,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let response = self.transport.observe_session(
            session_id,
            method,
            &params.to_string(),
            max_bytes,
            left(deadline)?,
        )?;
        serde_json::from_str(&response).map_err(|_| BrowserFailure::Unavailable)
    }

    pub(super) fn read_oopif_element(
        &self,
        session_id: &str,
        backend_node_id: u64,
        navigation: u64,
        deadline: Instant,
    ) -> Result<(PageElement, String, String), BrowserFailure> {
        let sessions = self.transport.oopif_sessions();
        let target_id = sessions
            .iter()
            .find(|item| item.session_id == session_id)
            .map(|item| item.target_id.clone());
        let value = self.resolve_in_oopif_session(
            session_id,
            target_id.as_deref(),
            backend_node_id,
            deadline,
        )?;
        if value.get("exceptionDetails").is_some() {
            return Err(BrowserFailure::Unavailable);
        }
        let mut page: PageElement = serde_json::from_value(value["result"]["value"].clone())
            .map_err(|_| BrowserFailure::StaleHandle)?;
        let (top_title, top_viewport) = self.read_top_frame_meta(navigation, deadline)?;
        let (offset_x, offset_y) = self
            .oopif_viewport_offset(&sessions, session_id, false, deadline)
            .or_else(|| self.oopif_viewport_offset(&sessions, session_id, true, deadline))
            .ok_or(BrowserFailure::Unavailable)?;
        page.rect.x += offset_x + top_viewport.x;
        page.rect.y += offset_y + top_viewport.y;
        page.viewport = top_viewport;
        if !top_title.is_empty() {
            page.title = top_title;
        }
        let (role, name) = match self.read_session(
            Some(session_id),
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId": backend_node_id, "fetchRelatives": false}),
            ELEMENT_BYTES,
            deadline,
        ) {
            Ok(tree) => {
                let node = &tree["nodes"][0];
                let text = |field: &str| node[field]["value"].as_str().unwrap_or("").to_owned();
                (text("role"), text("name"))
            }
            Err(_) => (String::new(), String::new()),
        };
        Ok((page, role, name))
    }

    pub(super) fn probe_oopif_selection(
        &self,
        top_title: &str,
        top_viewport: Viewport,
        deadline: Instant,
    ) -> Result<Option<PageElement>, BrowserFailure> {
        if !top_viewport.admitted() {
            return Ok(None);
        }
        let sessions = self.transport.probe_oopifs(left(deadline)?)?;
        if sessions.is_empty() {
            return Ok(None);
        }
        let child_script = format!("{READ_SELECTION}(true)");
        let mut found = None;
        for session in &sessions {
            let Ok(context) =
                self.oopif_world(&session.session_id, Some(&session.target_id), deadline)
            else {
                continue;
            };
            let Ok(response) = self.read_session(
                Some(&session.session_id),
                "Runtime.evaluate",
                json!({"expression": child_script, "contextId": context, "returnByValue": true}),
                ELEMENT_BYTES,
                deadline,
            ) else {
                continue;
            };
            if response.get("exceptionDetails").is_some() {
                continue;
            }
            let Ok(SelectionProbe::Found {
                found: true,
                mut page,
            }) = serde_json::from_value::<SelectionProbe>(response["result"]["value"].clone())
            else {
                continue;
            };
            if let Some((offset_x, offset_y)) =
                self.oopif_viewport_offset(&sessions, &session.session_id, true, deadline)
            {
                page.rect.x += offset_x + top_viewport.x;
                page.rect.y += offset_y + top_viewport.y;
                page.viewport = top_viewport;
                if !top_title.is_empty() {
                    page.title = top_title.to_owned();
                }
                found = Some(page);
                break;
            }
        }
        self.transport
            .finish_oopif_probe(&sessions, Duration::from_secs(1));
        Ok(found)
    }

    fn read_top_frame_meta(
        &self,
        navigation: u64,
        deadline: Instant,
    ) -> Result<(String, Viewport), BrowserFailure> {
        let value =
            self.evaluate_in_agent_world(Some(navigation), READ_TOP_META, ELEMENT_BYTES, deadline)?;
        let meta: TopFrameMeta =
            serde_json::from_value(value).map_err(|_| BrowserFailure::Unavailable)?;
        if !meta.viewport.admitted() {
            return Err(BrowserFailure::Unavailable);
        }
        Ok((meta.title, meta.viewport))
    }

    pub(super) fn oopif_world(
        &self,
        session_id: &str,
        known_frame_id: Option<&str>,
        deadline: Instant,
    ) -> Result<u64, BrowserFailure> {
        if let Some(frame_id) = known_frame_id
            && let Ok(created) = self.read_session(
                Some(session_id),
                "Page.createIsolatedWorld",
                json!({"frameId": frame_id, "worldName": WORLD_NAME}),
                RESULT_BYTES,
                deadline,
            )
            && let Some(id) = created["executionContextId"].as_u64()
        {
            return Ok(id);
        }
        let tree = self.read_session(
            Some(session_id),
            "Page.getFrameTree",
            json!({}),
            ELEMENT_BYTES,
            deadline,
        )?;
        let frame_id = tree["frameTree"]["frame"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(BrowserFailure::Unavailable)?;
        let created = self.read_session(
            Some(session_id),
            "Page.createIsolatedWorld",
            json!({"frameId": frame_id, "worldName": WORLD_NAME}),
            RESULT_BYTES,
            deadline,
        )?;
        created["executionContextId"]
            .as_u64()
            .ok_or(BrowserFailure::Unavailable)
    }

    fn resolve_in_oopif_session(
        &self,
        session_id: &str,
        known_frame_id: Option<&str>,
        backend_node_id: u64,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let context = self.oopif_world(session_id, known_frame_id, deadline)?;
        let resolved = self.read_session(
            Some(session_id),
            "DOM.resolveNode",
            json!({"backendNodeId": backend_node_id, "executionContextId": context}),
            ELEMENT_BYTES,
            deadline,
        )?;
        let object = resolved["object"]["objectId"]
            .as_str()
            .ok_or(BrowserFailure::StaleHandle)?;
        let result = self.read_session(
            Some(session_id),
            "Runtime.callFunctionOn",
            json!({
                "objectId": object,
                "functionDeclaration": READ_ELEMENT,
                "arguments": [{"value": true}],
                "returnByValue": true
            }),
            ELEMENT_BYTES,
            deadline,
        );
        let _ = self.read_session(
            Some(session_id),
            "Runtime.releaseObject",
            json!({"objectId": object}),
            RESULT_BYTES,
            deadline,
        );
        result
    }

    fn oopif_viewport_offset(
        &self,
        sessions: &[OopifSession],
        session_id: &str,
        ensure_dom: bool,
        deadline: Instant,
    ) -> Option<(f64, f64)> {
        let chain = oopif_chain(sessions, session_id);
        if chain.is_empty() {
            return None;
        }
        let mut enabled_parents: Vec<Option<String>> = Vec::new();
        let (mut total_x, mut total_y, mut ok) = (0.0, 0.0, true);
        for (parent_sid, target_id) in &chain {
            let sid = parent_sid.as_deref();
            if ensure_dom
                && self
                    .read_session(sid, "DOM.enable", json!({}), RESULT_BYTES, deadline)
                    .is_ok()
            {
                enabled_parents.push(parent_sid.clone());
            }
            let origin = self
                .read_session(
                    sid,
                    "DOM.getFrameOwner",
                    json!({"frameId": target_id}),
                    RESULT_BYTES,
                    deadline,
                )
                .ok()
                .and_then(|v| v["backendNodeId"].as_u64())
                .and_then(|bid| {
                    let model = self
                        .read_session(
                            sid,
                            "DOM.getBoxModel",
                            json!({"backendNodeId": bid}),
                            BOX_MODEL_BYTES,
                            deadline,
                        )
                        .ok()?;
                    content_origin(&model)
                });
            match origin {
                Some((left, top)) => {
                    total_x += left;
                    total_y += top;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !self.transport.annotating() {
            for parent_sid in enabled_parents.iter().rev() {
                let _ = self.read_session(
                    parent_sid.as_deref(),
                    "DOM.disable",
                    json!({}),
                    RESULT_BYTES,
                    deadline,
                );
            }
        }
        ok.then_some((total_x, total_y))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::browser::devtools::{snapshot::DocumentStamp, transport::Settled};

    struct NestedOopifTransport {
        sessions: Vec<OopifSession>,
        calls: Mutex<Vec<(Option<String>, String)>>,
        probed: Mutex<bool>,
        finished_probe: Mutex<bool>,
    }

    impl NestedOopifTransport {
        fn new() -> Self {
            Self {
                sessions: vec![
                    OopifSession {
                        session_id: "sess-outer".into(),
                        target_id: "frame-outer".into(),
                        parent_session_id: None,
                    },
                    OopifSession {
                        session_id: "sess-doc".into(),
                        target_id: "frame-doc".into(),
                        parent_session_id: Some("sess-outer".into()),
                    },
                ],
                calls: Mutex::new(Vec::new()),
                probed: Mutex::new(false),
                finished_probe: Mutex::new(false),
            }
        }

        fn jpeg_response() -> String {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let jpeg = [
                0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x03, 0x20, 0x04, 0xB0, 0x03,
            ];
            json!({"data": STANDARD.encode(jpeg)}).to_string()
        }
    }

    impl CdpTransport for NestedOopifTransport {
        fn call(&self, _: &str, _: &str, _: usize, _: Duration) -> Result<String, BrowserFailure> {
            unreachable!("OOPIF Annotate must remain permitless")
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
            _: usize,
            _: Duration,
        ) -> Result<String, BrowserFailure> {
            self.calls
                .lock()
                .unwrap()
                .push((session_id.map(str::to_owned), method.to_owned()));
            let params: Value = serde_json::from_str(params).unwrap();
            match (session_id, method) {
                (None, "Target.getTargetInfo") => {
                    Ok(json!({"targetInfo": {"targetId": "main"}}).to_string())
                }
                (None, "Page.createIsolatedWorld") => {
                    Ok(json!({"executionContextId": 10}).to_string())
                }
                (None, "Runtime.evaluate") => {
                    let expr = params["expression"].as_str().unwrap_or("");
                    if expr.contains("probeChildFrames") {
                        Ok(json!({
                            "result": {
                                "value": {
                                    "probeChildFrames": true,
                                    "hasInaccessibleFrame": true,
                                    "title": "Claude Doc",
                                    "viewport": {
                                        "x": 0.0, "y": 40.0,
                                        "width": 1200.0, "height": 800.0,
                                        "clientWidth": 1200.0, "clientHeight": 800.0,
                                        "scale": 1.0
                                    }
                                }
                            }
                        })
                        .to_string())
                    } else {
                        Ok(json!({
                            "result": {
                                "value": {
                                    "title": "Claude Doc",
                                    "viewport": {
                                        "x": 0.0, "y": 40.0,
                                        "width": 1200.0, "height": 800.0,
                                        "clientWidth": 1200.0, "clientHeight": 800.0,
                                        "scale": 1.0
                                    }
                                }
                            }
                        })
                        .to_string())
                    }
                }
                (None, "Page.getFrameTree") => {
                    Ok(json!({"frameTree": {"frame": {"id": "main"}}}).to_string())
                }
                (Some("sess-outer"), "Page.createIsolatedWorld") => {
                    Ok(json!({"executionContextId": 20}).to_string())
                }
                (Some("sess-outer"), "Runtime.evaluate") => {
                    Ok(json!({"result": {"value": null}}).to_string())
                }
                (Some("sess-doc"), "Page.createIsolatedWorld") => {
                    Ok(json!({"executionContextId": 30}).to_string())
                }
                (Some("sess-doc"), "Runtime.evaluate") => Ok(json!({
                    "result": {
                        "value": {
                            "found": true,
                            "page": {
                                "selector": "#editor > p",
                                "positional": "html > body > div > p",
                                "text": "Yes to both.\n\nKeep the ProseMirror highlight.",
                                "sensitive": false,
                                "controls": false,
                                "title": "Inner Frame",
                                "rect": {"x": 16.0, "y": 24.0, "width": 320.0, "height": 52.0},
                                "viewport": {
                                    "x": 0.0, "y": 0.0,
                                    "width": 800.0, "height": 600.0,
                                    "clientWidth": 800.0, "clientHeight": 600.0,
                                    "scale": 1.0
                                }
                            }
                        }
                    }
                })
                .to_string()),
                (Some("sess-doc"), "DOM.resolveNode") => {
                    Ok(json!({"object": {"objectId": "obj-oopif-p"}}).to_string())
                }
                (Some("sess-doc"), "Runtime.callFunctionOn") => {
                    assert_eq!(params["arguments"][0]["value"], json!(true));
                    Ok(json!({
                        "result": {
                            "value": {
                                "selector": "#editor > p",
                                "positional": "html > body > div > p",
                                "text": "Yes to both.",
                                "sensitive": false,
                                "controls": false,
                                "title": "Inner Frame",
                                "rect": {"x": 16.0, "y": 24.0, "width": 200.0, "height": 22.0},
                                "viewport": {
                                    "x": 0.0, "y": 0.0,
                                    "width": 800.0, "height": 600.0,
                                    "clientWidth": 800.0, "clientHeight": 600.0,
                                    "scale": 1.0
                                }
                            }
                        }
                    })
                    .to_string())
                }
                (Some("sess-doc"), "Runtime.releaseObject") => Ok("{}".into()),
                (Some("sess-doc"), "Accessibility.getPartialAXTree") => Ok(json!({
                    "nodes": [{
                        "role": {"value": "paragraph"},
                        "name": {"value": "Yes to both."}
                    }]
                })
                .to_string()),
                (Some("sess-outer"), "DOM.getFrameOwner") if params["frameId"] == "frame-doc" => {
                    Ok(json!({"backendNodeId": 201}).to_string())
                }
                (Some("sess-outer"), "DOM.getBoxModel") if params["backendNodeId"] == 201 => {
                    Ok(json!({
                        "model": {
                            "content": [20.0, 30.0, 820.0, 30.0, 820.0, 630.0, 20.0, 630.0]
                        }
                    })
                    .to_string())
                }
                (None, "DOM.getFrameOwner") if params["frameId"] == "frame-outer" => {
                    Ok(json!({"backendNodeId": 101}).to_string())
                }
                (None, "DOM.getBoxModel") if params["backendNodeId"] == 101 => Ok(json!({
                    "model": {
                        "content": [100.0, 80.0, 1000.0, 80.0, 1000.0, 720.0, 100.0, 720.0]
                    }
                })
                .to_string()),
                (
                    _,
                    "DOM.enable"
                    | "DOM.disable"
                    | "Overlay.enable"
                    | "Overlay.disable"
                    | "DOM.getDocument"
                    | "Overlay.setInspectMode"
                    | "Overlay.hideHighlight"
                    | "Overlay.setShowHinge",
                ) => Ok("{}".into()),
                (None, "Page.captureScreenshot") => Ok(Self::jpeg_response()),
                other => panic!("unexpected CDP call: {other:?} {params}"),
            }
        }

        fn oopif_sessions(&self) -> Vec<OopifSession> {
            self.sessions.clone()
        }

        fn probe_oopifs(&self, _: Duration) -> Result<Vec<OopifSession>, BrowserFailure> {
            *self.probed.lock().unwrap() = true;
            Ok(self.sessions.clone())
        }

        fn finish_oopif_probe(&self, _: &[OopifSession], _: Duration) {
            *self.finished_probe.lock().unwrap() = true;
        }

        fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
            Ok(DocumentStamp {
                navigation_id: 1,
                generation: 1,
            })
        }

        fn issued(&self) -> bool {
            false
        }

        fn settled(&self, _: DocumentStamp) -> Result<Option<Settled>, BrowserFailure> {
            Ok(None)
        }
    }

    #[test]
    fn nested_oopif_selection_chains_frame_owner_offsets_and_detaches_cleanly() {
        let port = CdpPort::new(NestedOopifTransport::new());
        let picked = port
            .pick_text_selection()
            .expect("selection succeeds")
            .expect("selection captured from nested OOPIF");
        assert_eq!(
            picked.page.text,
            "Yes to both.\n\nKeep the ProseMirror highlight."
        );
        assert_eq!(picked.page.title, "Claude Doc");
        // x = 16 (doc) + 20 (outer iframe) + 100 (top iframe) + 0 (top scrollX)
        assert_eq!(picked.page.rect.x, 136.0);
        // y = 24 (doc) + 30 (outer iframe) + 80 (top iframe) + 40 (top scrollY)
        assert_eq!(picked.page.rect.y, 174.0);
        assert_eq!(picked.page.viewport.y, 40.0);
        assert!(*port.transport.probed.lock().unwrap());
        assert!(*port.transport.finished_probe.lock().unwrap());
        let calls = port.transport.calls.lock().unwrap();
        assert!(calls.iter().any(|(s, m)| s.is_none() && m == "DOM.disable"));
    }

    #[test]
    fn nested_oopif_element_pick_resolves_in_child_session_and_pauses_all_overlays() {
        let port = CdpPort::new(NestedOopifTransport::new());
        let picked = port
            .pick_element_in_session(55, Some("sess-doc"))
            .expect("OOPIF pick succeeds");
        assert_eq!(picked.page.text, "Yes to both.");
        assert_eq!(picked.role, "paragraph");
        assert_eq!(picked.name, "Yes to both.");
        assert_eq!(picked.page.title, "Claude Doc");
        assert_eq!(picked.page.rect.x, 136.0);
        assert_eq!(picked.page.rect.y, 174.0);
        let calls = port.transport.calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|(s, m)| s.as_deref() == Some("sess-doc") && m == "Overlay.setInspectMode")
        );
    }

    #[test]
    fn start_and_stop_inspect_enable_and_clean_up_oopif_overlays() {
        let port = CdpPort::new(NestedOopifTransport::new());
        assert_eq!(port.start_inspect(), Ok(()));
        assert_eq!(port.stop_inspect(), Ok(()));
        let calls = port.transport.calls.lock().unwrap();
        for sid in ["sess-outer", "sess-doc"] {
            assert!(
                calls
                    .iter()
                    .any(|(s, m)| s.as_deref() == Some(sid) && m == "Overlay.setInspectMode"),
                "expected Overlay.setInspectMode on {sid}"
            );
            assert!(
                calls
                    .iter()
                    .any(|(s, m)| s.as_deref() == Some(sid) && m == "Overlay.disable"),
                "expected Overlay.disable on {sid}"
            );
            assert!(
                calls
                    .iter()
                    .any(|(s, m)| s.as_deref() == Some(sid) && m == "DOM.disable"),
                "expected DOM.disable on {sid}"
            );
        }
    }

    #[test]
    fn oopif_chain_breaks_cycles_and_respects_max_depth() {
        let cyclic = vec![
            OopifSession {
                session_id: "a".into(),
                target_id: "fa".into(),
                parent_session_id: Some("b".into()),
            },
            OopifSession {
                session_id: "b".into(),
                target_id: "fb".into(),
                parent_session_id: Some("a".into()),
            },
        ];
        assert_eq!(oopif_chain(&cyclic, "a").len(), 2);
    }
}
