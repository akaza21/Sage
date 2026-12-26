use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{BridgeError, Pending, SdkBridge};
use crate::sdk::config::{EFFORT_ID, MODE_ID, MODEL_ID, SessionSettings};
use sage_acp_core::{MessageFields, Prompt, Resource, admit_sizes};
use sage_acp_protocol::{intent::CapabilitySnapshotV1, permissions::PermissionDecision};
use sage_core::limits::PROMPT_IMAGE_TOTAL_BYTES;

const REQUEUE_WITHIN_MS: u64 = 10_000;

#[derive(Debug, Clone)]
pub(in crate::sdk) enum BridgeCommand<'a> {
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
    pub(in crate::sdk) fn outbound(
        &mut self,
        command: BridgeCommand<'_>,
    ) -> Result<Value, BridgeError> {
        match command {
            BridgeCommand::Initialize => self.initialize(Pending::Initialize),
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
                if let Some(uuid) = message_id.and_then(super::controls::message_uuid) {
                    self.waiting_prompt = Some(uuid.clone());
                    if self.declining && self.requeue {
                        user["requeue_if_interrupted_within_ms"] = REQUEUE_WITHIN_MS.into();
                        self.requeuable = Some(uuid.clone());
                    }
                    user["uuid"] = uuid.into();
                }
                Ok(user)
            }
            BridgeCommand::Prompt { .. } => Err(BridgeError::Unsupported),
            BridgeCommand::Cancel if self.stop_unfinished() => self.next_stop_step(),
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

    pub(super) fn initialize(&mut self, pending: Pending) -> Result<Value, BridgeError> {
        self.control(
            json!({
                "subtype": "initialize",
                "perTaskStopAffordance": true,
                "forwardSubagentText": true,
            }),
            pending,
        )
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

pub(super) fn image_blocks(prompt: &Prompt) -> impl Iterator<Item = Value> + '_ {
    prompt.images.0.iter().map(|image| {
        let media_type = sniff(&image.bytes)
            .filter(|mime| mime.starts_with("image/"))
            .unwrap_or_else(|| image.media_type.as_str());
        base64_block("image", media_type, &image.bytes)
    })
}

pub(super) fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn context(uri: &str, body: &str) -> String {
    format!("<context ref=\"{uri}\">\n{body}\n</context>")
}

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
    content.push(text_block(prompt.as_str()));
    content.extend(image_blocks(prompt));
    content.extend(prompt.resources.0.iter().map(resource_block));
    for mention in prompt.mentions.blocks(embedded) {
        let text = mention_text(&mention).ok_or(BridgeError::Unsupported)?;
        content.push(text_block(&text));
    }
    Ok(content)
}

fn resource_block(resource: &Resource) -> Value {
    let bytes = &resource.bytes;
    let mut uri = url::Url::parse("sage-attachment:///").expect("static URI");
    uri.set_path(&format!("{}/{}", resource.id, resource.name));
    let readable = std::str::from_utf8(bytes).ok().filter(|body| {
        serde_json::to_string(body).is_ok_and(|text| text.len() <= bytes.len() * 4 / 3 + 4)
    });
    if let Some(body) = readable {
        return text_block(&context(uri.as_str(), body));
    }
    match sniff(bytes) {
        Some(pdf @ "application/pdf") => base64_block("document", pdf, bytes),
        Some(media_type) => base64_block("image", media_type, bytes),
        None => text_block(&context(
            uri.as_str(),
            "(Binary file not shown: only images and PDFs can be sent to Claude Code.)",
        )),
    }
}

fn mention_text(mention: &Value) -> Option<String> {
    match mention.text("type")? {
        "resource" => {
            let resource = &mention["resource"];
            Some(context(resource.text("uri")?, resource.text("text")?))
        }
        "resource_link" => {
            let uri = mention.text("uri")?;
            let url = url::Url::parse(uri).ok()?;
            let path = (url.scheme() == "file").then(|| url.to_file_path().ok())??;
            if sage_acp_core::path_is_secret(&path, false) {
                return Some(context(
                    uri,
                    "(Not attached: Sage does not send credential files.)",
                ));
            }
            let path = path.display().to_string();
            Some(if path.contains(char::is_whitespace) {
                format!("@\"{path}\"")
            } else {
                format!("@{path}")
            })
        }
        _ => None,
    }
}

fn sniff(bytes: &[u8]) -> Option<&'static str> {
    match bytes.get(..12).unwrap_or(bytes) {
        head if head.len() < 10 => None,
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Some("image/webp"),
        [b'%', b'P', b'D', b'F', ..] => Some("application/pdf"),
        _ => None,
    }
}

fn base64_block(kind: &str, media_type: &str, bytes: &[u8]) -> Value {
    json!({"type": kind, "source": {
        "type": "base64", "media_type": media_type, "data": STANDARD.encode(bytes),
    }})
}
