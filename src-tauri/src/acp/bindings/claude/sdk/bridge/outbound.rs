use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{BridgeError, Pending, SdkBridge};
use crate::acp::{
    attached_context::files::images::admit_sizes,
    bindings::claude::sdk::config::{EFFORT_ID, MODE_ID, MODEL_ID, SessionSettings},
    transcript_quote::Prompt,
};
use sage_acp_protocol::{intent::CapabilitySnapshotV1, permissions::PermissionDecision};
use sage_core::limits::PROMPT_IMAGE_TOTAL_BYTES;

/// Claude Code reads at most ten seconds from the start of the model request
/// that carries the prompt.
const REQUEUE_WITHIN_MS: u64 = 10_000;

#[derive(Debug, Clone)]
pub(in crate::acp::bindings::claude::sdk) enum BridgeCommand<'a> {
    Initialize,
    StartSession,
    Prompt {
        client_request_id: String,
        prompt: &'a Prompt,
        capabilities: Option<&'a CapabilitySnapshotV1>,
        message_id: Option<&'a str>,
    },
    Cancel,
    SetMode(&'a str),
    SetConfig {
        config_id: &'a str,
        value: &'a str,
    },
    ResolvePermission {
        wire_id: &'a str,
        decision: &'a PermissionDecision,
    },
    CancelPermission {
        wire_id: &'a str,
    },
}

impl SdkBridge {
    /// Every command maps directly to a single native SDK frame, with no
    /// synthetic ACP JSON-RPC envelope in between.
    pub(in crate::acp::bindings::claude::sdk) fn outbound(
        &mut self,
        command: BridgeCommand<'_>,
    ) -> Result<Value, BridgeError> {
        match command {
            // Sage shows a stop control on each background task, so a
            // cancelled turn leaves the others running. Subagent text is
            // forwarded so the subagent view shows what it wrote.
            BridgeCommand::Initialize => self.control(
                json!({
                    "subtype": "initialize",
                    "perTaskStopAffordance": true,
                    "forwardSubagentText": true,
                }),
                Pending::Initialize,
            ),
            BridgeCommand::StartSession => {
                self.control(json!({"subtype": "get_settings"}), Pending::Session)
            }
            BridgeCommand::Prompt {
                client_request_id,
                prompt,
                capabilities,
                message_id,
            } if self.prompt.is_none() => {
                let content = prompt_content(prompt, capabilities)?;
                self.prompt = Some(client_request_id);
                self.prompted = true;
                self.interrupted = false;
                self.requeuable = None;
                self.auth_error = None;
                let mut user = json!({
                    "type": "user",
                    "session_id": self.session_id,
                    "message": {"role": "user", "content": content},
                    "parent_tool_use_id": null,
                });
                // The turn's id names its checkpoint, for undo.
                if let Some(uuid) = message_id.and_then(super::controls::message_uuid) {
                    self.waiting_prompt = Some(uuid.clone());
                    // Sage's interrupt of the run it declines may stop the run
                    // that takes this prompt in; Claude Code then queues it again.
                    if self.declining && self.requeue {
                        user["requeue_if_interrupted_within_ms"] = REQUEUE_WITHIN_MS.into();
                        self.requeuable = Some(uuid.clone());
                    }
                    user["uuid"] = uuid.into();
                }
                Ok(user)
            }
            BridgeCommand::Prompt { .. } => Err(BridgeError::Unsupported),
            BridgeCommand::Cancel => {
                self.interrupted = self.prompt.is_some();
                self.stop()
            }
            BridgeCommand::SetMode(mode) => {
                self.require(|settings| settings.has_mode(mode))?;
                let request = json!({"subtype": "set_permission_mode", "mode": mode});
                self.control(request, Pending::Mode(mode.to_owned()))
            }
            BridgeCommand::SetConfig { config_id, value } => self.config_option(config_id, value),
            BridgeCommand::ResolvePermission { wire_id, decision } => {
                self.permission_reply(wire_id, decision)
            }
            BridgeCommand::CancelPermission { wire_id } => self.cancel_permission(wire_id),
        }
    }

    fn config_option(&mut self, config_id: &str, value: &str) -> Result<Value, BridgeError> {
        let request = match config_id {
            MODE_ID => {
                self.require(|settings| settings.has_mode(value))?;
                json!({"subtype": "set_permission_mode", "mode": value})
            }
            MODEL_ID => {
                self.require(|settings| settings.has_model(value))?;
                json!({"subtype": "set_model", "model": value})
            }
            EFFORT_ID => {
                self.require(|settings| settings.has_effort(value))?;
                json!({
                    "subtype": "apply_flag_settings",
                    "settings": {"effortLevel": SessionSettings::effort_setting(value)},
                })
            }
            _ => return Err(BridgeError::Unsupported),
        };
        let pending = Pending::Option {
            config_id: config_id.to_owned(),
            value: value.to_owned(),
        };
        self.control(request, pending)
    }

    fn require(&self, check: impl FnOnce(&SessionSettings) -> bool) -> Result<(), BridgeError> {
        self.settings
            .as_ref()
            .filter(|settings| check(settings))
            .map(drop)
            .ok_or(BridgeError::Unsupported)
    }
}

/// Encodes a prompt directly into Claude Code `user` content blocks: main text,
/// attached images, embedded/attached files, and `@path` mentions.
pub(super) fn prompt_content(
    prompt: &Prompt,
    capabilities: Option<&CapabilitySnapshotV1>,
) -> Result<Vec<Value>, BridgeError> {
    let embedded = capabilities.is_some_and(|cap| cap.prompt_resources);
    if !prompt.resources.0.is_empty() && !embedded {
        return Err(BridgeError::Unsupported);
    }
    if !prompt.images.is_empty() {
        if !capabilities.is_some_and(|cap| cap.prompt_images) {
            return Err(BridgeError::Unsupported);
        }
        admit_sizes(
            prompt.images.0.iter().map(|img| img.bytes.len()),
            PROMPT_IMAGE_TOTAL_BYTES,
        )
        .map_err(|_| BridgeError::Unsupported)?;
    }

    let mut content = Vec::with_capacity(1 + prompt.images.0.len() + prompt.resources.0.len());
    content.push(json!({"type": "text", "text": prompt.as_str()}));

    for image in prompt.images.0.iter() {
        let encoded = STANDARD.encode(&image.bytes);
        let media_type = sniff(&encoded)
            .filter(|mime| mime.starts_with("image/"))
            .unwrap_or_else(|| image.media_type.as_str());
        content.push(base64_block("image", media_type, &encoded));
    }

    for resource in prompt.resources.0.iter() {
        let mut uri = url::Url::parse("sage-attachment:///").expect("static URI");
        uri.set_path(&format!("{}/{}", resource.id, resource.name));
        let uri_str = uri.to_string();
        match std::str::from_utf8(&resource.bytes) {
            Ok(body)
                if serde_json::to_string(body)
                    .is_ok_and(|s| s.len() <= resource.bytes.len() * 4 / 3 + 4) =>
            {
                let context = format!("<context ref=\"{uri_str}\">\n{body}\n</context>");
                content.push(json!({"type": "text", "text": context}));
            }
            _ => {
                let encoded = STANDARD.encode(&resource.bytes);
                let block = match sniff(&encoded) {
                    Some("application/pdf") => {
                        base64_block("document", "application/pdf", &encoded)
                    }
                    Some(media_type) => base64_block("image", media_type, &encoded),
                    None => json!({"type": "text", "text": format!(
                        "<context ref=\"{uri_str}\">\n(Binary file not shown: only images and PDFs can be sent to Claude Code.)\n</context>"
                    )}),
                };
                content.push(block);
            }
        }
    }

    for mention in prompt.mentions.blocks(embedded) {
        match mention.get("type").and_then(Value::as_str) {
            Some("resource") => {
                let res = &mention["resource"];
                let uri = res
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or(BridgeError::Unsupported)?;
                let body = res
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(BridgeError::Unsupported)?;
                let context = format!("<context ref=\"{uri}\">\n{body}\n</context>");
                content.push(json!({"type": "text", "text": context}));
            }
            Some("resource_link") => {
                let uri = mention
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or(BridgeError::Unsupported)?;
                let path = url::Url::parse(uri)
                    .ok()
                    .filter(|url| url.scheme() == "file")
                    .and_then(|url| url.to_file_path().ok())
                    .ok_or(BridgeError::Unsupported)?;
                if crate::acp::prompt_files::secrets::path_is_secret(&path, false) {
                    let context = format!(
                        "<context ref=\"{uri}\">\n(Not attached: Sage does not send credential files.)\n</context>"
                    );
                    content.push(json!({"type": "text", "text": context}));
                } else {
                    let path = path.display().to_string();
                    let formatted = if path.contains(char::is_whitespace) {
                        format!("@\"{path}\"")
                    } else {
                        format!("@{path}")
                    };
                    content.push(json!({"type": "text", "text": formatted}));
                }
            }
            _ => return Err(BridgeError::Unsupported),
        }
    }

    Ok(content)
}

fn sniff(blob: &str) -> Option<&'static str> {
    let head = STANDARD.decode(blob.get(..16)?).ok()?;
    match head.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Some("image/webp"),
        [b'%', b'P', b'D', b'F', ..] => Some("application/pdf"),
        _ => None,
    }
}

fn base64_block(kind: &str, media_type: &str, data: &str) -> Value {
    json!({"type": kind, "source": {"type": "base64", "media_type": media_type, "data": data}})
}
