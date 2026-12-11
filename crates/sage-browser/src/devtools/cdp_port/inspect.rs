use serde_json::{Value, json};
use std::time::Duration;

use crate::BrowserFailure;

use super::{CdpPort, CdpTransport};

const STEP_TIMEOUT: Duration = Duration::from_secs(2);
const RESULT_BYTES: usize = 4096;
const BOX_MODEL_BYTES: usize = 16_384;

const BLUE: (u8, u8, u8) = (58, 131, 247);

pub const HIDE_OUTLINE: (&str, &str) = ("Overlay.setShowHinge", "{}");

const STOP: [(&str, &str); 5] = [
    (
        "Overlay.setInspectMode",
        r#"{"mode":"none","highlightConfig":{}}"#,
    ),
    ("Overlay.hideHighlight", "{}"),
    HIDE_OUTLINE,
    ("Overlay.disable", "{}"),
    ("DOM.disable", "{}"),
];

impl<T: CdpTransport> CdpPort<T> {
    pub fn start_inspect(&self) -> Result<(), BrowserFailure> {
        let started = [
            ("DOM.enable", "{}"),
            ("Overlay.enable", "{}"),
            ("DOM.getDocument", r#"{"depth":0,"pierce":true}"#),
        ]
        .into_iter()
        .try_for_each(|(method, params)| self.inspect_step(method, params))
        .and_then(|()| self.inspect_step("Overlay.setInspectMode", &inspect_params()));
        if started.is_err() {
            let _ = self.stop_inspect();
            return started;
        }
        self.start_oopif_inspect();
        Ok(())
    }

    pub fn stop_inspect(&self) -> Result<(), BrowserFailure> {
        self.stop_oopif_inspect();
        STOP.into_iter()
            .map(|(method, params)| self.inspect_step(method, params))
            .fold(Ok(()), Result::and)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn outline_hovered(&self, node_id: u64) -> Result<(), BrowserFailure> {
        let outline = self
            .transport
            .observe(
                "DOM.getBoxModel",
                &box_model_params(node_id),
                BOX_MODEL_BYTES,
                STEP_TIMEOUT,
            )
            .ok()
            .and_then(|model| outline_params(&model, 1.0));
        self.inspect_step(HIDE_OUTLINE.0, outline.as_deref().unwrap_or(HIDE_OUTLINE.1))
    }

    fn inspect_step(&self, method: &str, params: &str) -> Result<(), BrowserFailure> {
        self.transport
            .observe(method, params, RESULT_BYTES, STEP_TIMEOUT)
            .map(drop)
    }

    pub(crate) fn start_oopif_inspect(&self) {
        self.transport.set_oopif_auto_attach(true, STEP_TIMEOUT);
        let inspect = inspect_params();
        let sessions = self.transport.oopif_sessions();
        self.run_oopif_steps(
            &sessions,
            &[
                ("DOM.enable", "{}"),
                ("Overlay.enable", "{}"),
                ("DOM.getDocument", r#"{"depth":0,"pierce":true}"#),
                ("Overlay.setInspectMode", inspect.as_str()),
            ],
        );
    }

    pub(crate) fn pause_oopif_inspect(&self) {
        let sessions = self.transport.oopif_sessions();
        self.run_oopif_steps(
            &sessions,
            &[
                (
                    "Overlay.setInspectMode",
                    r#"{"mode":"none","highlightConfig":{}}"#,
                ),
                ("Overlay.hideHighlight", "{}"),
            ],
        );
    }

    pub(crate) fn stop_oopif_inspect(&self) {
        let mut sessions = self.transport.oopif_sessions();
        sessions.reverse();
        self.run_oopif_steps(
            &sessions,
            &[
                (
                    "Overlay.setInspectMode",
                    r#"{"mode":"none","highlightConfig":{}}"#,
                ),
                ("Overlay.hideHighlight", "{}"),
                ("Overlay.disable", "{}"),
                ("DOM.disable", "{}"),
            ],
        );
        self.transport.set_oopif_auto_attach(false, STEP_TIMEOUT);
    }

    fn run_oopif_steps(
        &self,
        sessions: &[crate::devtools::transport::OopifSession],
        steps: &[(&str, &str)],
    ) {
        for session in sessions {
            for &(method, params) in steps {
                let _ = self.transport.observe_session(
                    Some(&session.session_id),
                    method,
                    params,
                    RESULT_BYTES,
                    STEP_TIMEOUT,
                );
            }
        }
    }
}

fn rgba((r, g, b): (u8, u8, u8), a: f64) -> Value {
    json!({"r": r, "g": g, "b": b, "a": a})
}

pub fn inspect_params() -> String {
    let clear = rgba((0, 0, 0), 0.0);
    json!({
        "mode": "searchForNode",
        "highlightConfig": {
            "showInfo": false,
            "showStyles": false,
            "showRulers": false,
            "showAccessibilityInfo": false,
            "showExtensionLines": false,
            "contentColor": clear,
            "paddingColor": clear,
            "borderColor": clear,
            "marginColor": clear
        }
    })
    .to_string()
}

pub fn hovered_node(payload: &str) -> Option<u64> {
    if payload.len() > RESULT_BYTES {
        return None;
    }
    serde_json::from_str::<Value>(payload).ok()?["nodeId"]
        .as_u64()
        .filter(|id| *id > 0)
}

pub fn box_model_params(node_id: u64) -> String {
    json!({"nodeId": node_id}).to_string()
}

pub fn box_bounds(box_model: &str) -> Option<(f64, f64, f64, f64)> {
    if box_model.len() > BOX_MODEL_BYTES {
        return None;
    }
    let model = serde_json::from_str::<Value>(box_model).ok()?;
    quad_bounds(&model["model"]["border"]).or_else(|| quad_bounds(&model["model"]["content"]))
}

pub fn quads_bounds(quads_json: &str) -> Option<(f64, f64, f64, f64)> {
    if quads_json.len() > BOX_MODEL_BYTES {
        return None;
    }
    let value = serde_json::from_str::<Value>(quads_json).ok()?;
    let quads = value["quads"].as_array()?;
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for quad in quads {
        let Some((left, top, right, bottom)) = quad_bounds(quad) else {
            continue;
        };
        bounds = Some(match bounds {
            Some((l, t, r, b)) => (l.min(left), t.min(top), r.max(right), b.max(bottom)),
            None => (left, top, right, bottom),
        });
    }
    bounds
}

pub fn shifted_outline_params(
    (left, top, right, bottom): (f64, f64, f64, f64),
    (dx, dy): (f64, f64),
    zoom: f64,
) -> Option<String> {
    if !valid_zoom(zoom) || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    hinge_rect((left + dx, top + dy, right + dx, bottom + dy), zoom)
}
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn outline_params(box_model: &str, zoom: f64) -> Option<String> {
    shifted_outline_params(box_bounds(box_model)?, (0.0, 0.0), zoom)
}

fn valid_zoom(zoom: f64) -> bool {
    zoom.is_finite() && (0.25..=5.0).contains(&zoom)
}

fn quad_bounds(quad: &Value) -> Option<(f64, f64, f64, f64)> {
    let points = quad
        .as_array()?
        .iter()
        .map(Value::as_f64)
        .collect::<Option<Vec<_>>>()
        .filter(|points| points.len() == 8 && points.iter().all(|point| point.is_finite()))?;
    let span = |axis: usize| {
        points
            .iter()
            .skip(axis)
            .step_by(2)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &point| {
                (low.min(point), high.max(point))
            })
    };
    let ((left, right), (top, bottom)) = (span(0), span(1));
    (right > left && bottom > top).then_some((left, top, right, bottom))
}

fn hinge_rect((left, top, right, bottom): (f64, f64, f64, f64), zoom: f64) -> Option<String> {
    Some(
        json!({"hingeConfig": {
            "rect": {
                "x": left * zoom,
                "y": top * zoom,
                "width": (right - left) * zoom,
                "height": (bottom - top) * zoom
            },
            "contentColor": rgba((0, 0, 0), 0.0),
            "outlineColor": rgba(BLUE, 1.0)
        }})
        .to_string(),
    )
}
