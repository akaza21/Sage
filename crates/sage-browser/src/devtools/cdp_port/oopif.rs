use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::BrowserFailure;
use crate::devtools::transport::OopifSession;
use crate::element::{PageElement, Viewport};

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

pub fn oopif_chain(sessions: &[OopifSession], session_id: &str) -> Vec<(Option<String>, String)> {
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

pub fn content_origin(box_model: &Value) -> Option<(f64, f64)> {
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
    pub(crate) fn read_session(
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

    pub(crate) fn read_oopif_element(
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

    pub(crate) fn probe_oopif_selection(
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

    pub(crate) fn oopif_world(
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
