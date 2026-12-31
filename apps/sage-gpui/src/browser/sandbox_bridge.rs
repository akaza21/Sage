use std::rc::Rc;

use gpui::App;
use serde_json::{Value, json};

pub const SANDBOX_BRIDGE_BINDING: &str = "__sage_host_post";
pub const SANDBOX_BRIDGE_JS: &str = include_str!("sandbox_bridge.js");
pub const MAX_BRIDGE_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_BRIDGE_TEXT_CHARS: usize = 4000;
pub const MAX_BRIDGE_EXPORT_BYTES: usize = 48 * 1024;
pub const MAX_BRIDGE_SCROLL_PX: f32 = 50_000.0;
pub(super) const MAX_BRIDGE_MSGS_PER_BATCH: usize = 16;

const ALLOWED_EXPORT_MIMES: &[&str] = &[
    "text/plain",
    "text/csv",
    "text/markdown",
    "text/html",
    "application/json",
    "image/svg+xml",
];

#[derive(Debug, Clone, PartialEq)]
pub enum SandboxBridgeEvent {
    ThemeRequest,
    Scroll {
        x: f32,
        y: f32,
    },
    StagePrompt {
        text: String,
    },
    ExportData {
        filename: String,
        mime: String,
        content: String,
    },
    McpInitialize {
        id: Value,
    },
    McpMessage {
        id: Option<Value>,
        text: String,
    },
    MediaCodecError {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeRejectReason {
    Oversized,
    InvalidJson,
    UnsupportedMethod,
    InvalidPayload,
    BlockedMime,
}

pub type SandboxBridgeHandler = Rc<dyn Fn(SandboxBridgeEvent, &mut App)>;

fn export_extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "text/plain" => "txt",
        "text/csv" => "csv",
        "text/markdown" => "md",
        "text/html" => "html",
        "application/json" => "json",
        "image/svg+xml" => "svg",
        _ => "txt",
    }
}

pub fn sanitize_bridge_filename(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .take(96)
        .collect();
    let trimmed = cleaned.trim_matches(['.', '-', '_']);
    if trimmed.is_empty() || trimmed.contains("..") {
        "artifact-export.txt".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn sanitize_export_filename(raw: &str, mime: &str) -> String {
    let ext = export_extension_for_mime(mime);
    let base = sanitize_bridge_filename(raw);
    let stem = base
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(&base)
        .trim_matches(['.', '-', '_']);
    if stem.is_empty() || stem.contains("..") {
        format!("artifact-export.{ext}")
    } else {
        format!("{stem}.{ext}")
    }
}

fn is_extra_default_ignorable(c: char) -> bool {
    matches!(c, '\u{034f}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}')
        || matches!(
            c,
            '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{2065}' | '\u{3164}' | '\u{ffa0}'
        )
        || matches!(c, '\u{fe00}'..='\u{fe0e}' | '\u{fff0}'..='\u{fff8}' | '\u{e0000}'..='\u{e0fff}')
}

pub fn strip_invisible_unicode(raw: &str) -> String {
    let clean = sage_acp_core::neutralized(raw, true);
    let mut out = String::with_capacity(clean.len());
    let mut prev_visible = false;
    for c in clean.chars() {
        if c == '\u{fe0f}' {
            if prev_visible {
                out.push(c);
                prev_visible = false;
            }
            continue;
        }
        if sage_acp_core::is_format(c) || is_extra_default_ignorable(c) {
            continue;
        }
        prev_visible = !c.is_whitespace() && !c.is_control();
        out.push(c);
    }
    out
}

fn clamp_text(raw: &str, max_chars: usize) -> String {
    strip_invisible_unicode(raw)
        .trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(max_chars)
        .collect()
}

pub fn parse_sandbox_bridge_message(raw: &str) -> Result<SandboxBridgeEvent, BridgeRejectReason> {
    if raw.len() > MAX_BRIDGE_PAYLOAD_BYTES {
        return Err(BridgeRejectReason::Oversized);
    }
    let val: Value = serde_json::from_str(raw).map_err(|_| BridgeRejectReason::InvalidJson)?;
    let obj = val.as_object().ok_or(BridgeRejectReason::InvalidJson)?;
    if obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0") {
        let method = obj
            .get("method")
            .and_then(Value::as_str)
            .ok_or(BridgeRejectReason::InvalidPayload)?;
        let params = obj.get("params");
        return match method {
            "ui/initialize" => {
                let id = obj.get("id").cloned().unwrap_or(Value::Null);
                Ok(SandboxBridgeEvent::McpInitialize { id })
            }
            "ui/message" => {
                let text =
                    extract_mcp_message_text(params).ok_or(BridgeRejectReason::InvalidPayload)?;
                Ok(SandboxBridgeEvent::McpMessage {
                    id: obj.get("id").cloned(),
                    text,
                })
            }
            _ => Err(BridgeRejectReason::UnsupportedMethod),
        };
    }
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BridgeRejectReason::InvalidPayload)?;
    match kind {
        "sage:theme-request" => Ok(SandboxBridgeEvent::ThemeRequest),
        "sage:scroll" => {
            let x = obj
                .get("x")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| (v as f32).clamp(0.0, MAX_BRIDGE_SCROLL_PX))
                .ok_or(BridgeRejectReason::InvalidPayload)?;
            let y = obj
                .get("y")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| (v as f32).clamp(0.0, MAX_BRIDGE_SCROLL_PX))
                .ok_or(BridgeRejectReason::InvalidPayload)?;
            Ok(SandboxBridgeEvent::Scroll { x, y })
        }
        "sage:stage-prompt" => {
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .map(|s| clamp_text(s, MAX_BRIDGE_TEXT_CHARS))
                .filter(|s| !s.is_empty())
                .ok_or(BridgeRejectReason::InvalidPayload)?;
            Ok(SandboxBridgeEvent::StagePrompt { text })
        }
        "sage:export" => {
            let raw_mime = obj
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("text/plain")
                .trim()
                .to_ascii_lowercase();
            let base_mime = raw_mime.split(';').next().unwrap_or("").trim();
            if !ALLOWED_EXPORT_MIMES.contains(&base_mime) {
                return Err(BridgeRejectReason::BlockedMime);
            }
            let content = obj
                .get("content")
                .and_then(Value::as_str)
                .ok_or(BridgeRejectReason::InvalidPayload)?;
            if content.len() > MAX_BRIDGE_EXPORT_BYTES {
                return Err(BridgeRejectReason::Oversized);
            }
            let filename = sanitize_export_filename(
                obj.get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("export.txt"),
                base_mime,
            );
            Ok(SandboxBridgeEvent::ExportData {
                filename,
                mime: base_mime.to_owned(),
                content: content.to_owned(),
            })
        }
        "sage:media-error" => {
            let message = obj
                .get("message")
                .and_then(Value::as_str)
                .map(|s| clamp_text(s, 300))
                .unwrap_or_else(|| "Codec not supported in embedded player.".to_owned());
            Ok(SandboxBridgeEvent::MediaCodecError { message })
        }
        _ => Err(BridgeRejectReason::UnsupportedMethod),
    }
}

fn extract_mcp_message_text(params: Option<&Value>) -> Option<String> {
    let params = params?;
    if let Some(direct) = params.get("text").and_then(Value::as_str) {
        let clamped = clamp_text(direct, MAX_BRIDGE_TEXT_CHARS);
        return (!clamped.is_empty()).then_some(clamped);
    }
    let content = params.get("content")?;
    if let Some(obj) = content.as_object() {
        let text = (obj.get("type").and_then(Value::as_str) == Some("text"))
            .then(|| obj.get("text").and_then(Value::as_str))
            .flatten()?;
        let clamped = clamp_text(text, MAX_BRIDGE_TEXT_CHARS);
        return (!clamped.is_empty()).then_some(clamped);
    }
    let arr = content.as_array()?;
    let joined: String = arr
        .iter()
        .filter_map(|part| {
            (part.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| part.get("text").and_then(Value::as_str))
                .flatten()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let clamped = clamp_text(&joined, MAX_BRIDGE_TEXT_CHARS);
    (!clamped.is_empty()).then_some(clamped)
}

pub(super) fn build_host_bridge_js(payload: &Value) -> String {
    let encoded = payload
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!("if(window.__sage_receive_host){{window.__sage_receive_host({encoded});}}")
}

pub fn theme_bridge_payload(dark: bool) -> Value {
    json!({
        "type": "sage:theme",
        "isDark": dark,
        "scheme": if dark { "dark" } else { "light" },
    })
}

pub fn mcp_init_reply_payload(id: Value, dark: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "protocolVersion": "2026-01-26",
            "hostInfo": { "name": "Sage", "version": env!("CARGO_PKG_VERSION") },
            "hostContext": {
                "theme": if dark { "dark" } else { "light" },
                "displayMode": "inline",
            },
            "hostCapabilities": {
                "message": { "text": {} }
            }
        }
    })
}

pub fn mcp_message_reply_payload(id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "isError": false }
    })
}

pub fn mcp_error_reply_payload(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

pub fn rejected_mcp_request_reply(raw: &str) -> Option<Value> {
    if raw.len() > MAX_BRIDGE_PAYLOAD_BYTES {
        return None;
    }
    let val: Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    let is_msg = obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && obj.get("method").and_then(Value::as_str) == Some("ui/message");
    let id = is_msg.then(|| obj.get("id")).flatten()?.clone();
    (!id.is_null()).then(|| mcp_error_reply_payload(id, -32000, "Invalid message format"))
}

pub fn update_bridge_payload(version: u64, title: &str) -> Value {
    json!({
        "type": "sage:update",
        "detail": { "version": version, "title": title },
    })
}

impl super::BrowserPane {
    pub fn new_media_sandbox(
        state: gpui::Entity<crate::state::WorkbenchState>,
        allowed_url: String,
        allowed_media_url: String,
        auth_token: String,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        Self::new_with_mode(
            state,
            super::viewport_hygiene::BrowserPaneMode::ArtifactSandbox(
                super::viewport_hygiene::ArtifactSandboxConfig::for_media(
                    allowed_url,
                    allowed_media_url,
                    auth_token,
                ),
            ),
            None,
            window,
            cx,
        )
    }

    pub fn set_sandbox_bridge_handler(&mut self, handler: SandboxBridgeHandler) {
        if self.mode.is_artifact_sandbox() {
            self.sandbox_bridge = Some(handler);
        }
    }

    pub fn push_sandbox_bridge_payload(&self, payload: Value) {
        if self.mode.is_artifact_sandbox() {
            self.send_worker(super::warm_start::WorkerCommand::PushSandboxEvent(payload));
        }
    }

    pub fn load_sandbox_revision(&mut self, url: String, cx: &mut gpui::Context<Self>) {
        if !self.mode.is_artifact_sandbox() || !self.mode.allows_navigation_to(&url) {
            return;
        }
        self.current_url = Some(url.clone());
        self.navigate_live_or_fallback(url, cx);
    }

    pub fn latest_frame_url(&self) -> Option<&str> {
        self.last_live_frame.as_ref().map(|f| f.url.as_str())
    }

    pub(super) fn apply_sandbox_bridge_messages(
        &mut self,
        msgs: Vec<String>,
        cx: &mut gpui::Context<Self>,
    ) {
        if msgs.is_empty() {
            return;
        }
        let Some(handler) = self.sandbox_bridge.clone() else {
            return;
        };
        let dark = self.last_dark_mode;
        for raw in msgs {
            let Ok(event) = parse_sandbox_bridge_message(&raw) else {
                if let Some(reply) = rejected_mcp_request_reply(&raw) {
                    self.push_sandbox_bridge_payload(reply);
                }
                continue;
            };
            match &event {
                SandboxBridgeEvent::ThemeRequest => {
                    self.push_sandbox_bridge_payload(theme_bridge_payload(dark));
                }
                SandboxBridgeEvent::McpInitialize { id } => {
                    self.push_sandbox_bridge_payload(mcp_init_reply_payload(id.clone(), dark));
                }
                SandboxBridgeEvent::McpMessage { id: Some(id), .. } => {
                    self.push_sandbox_bridge_payload(mcp_message_reply_payload(id.clone()));
                }
                _ => {}
            }
            handler(event, cx);
        }
    }
}
