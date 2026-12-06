use std::sync::Arc;

use sage_acp_protocol::contract::{ContractError, RequiredText};
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod dispatch;

use crate::{
    command_list::CommandMark, prompt_images::PromptImages, session_action::SessionAction,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub id: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resources(pub Arc<Vec<Resource>>);
impl Default for Resources {
    fn default() -> Self {
        static EMPTY: std::sync::OnceLock<Arc<Vec<Resource>>> = std::sync::OnceLock::new();
        Self(Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new()))))
    }
}
impl Resources {
    pub fn retained_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<Resource>()
            + self
                .0
                .iter()
                .map(|r| r.bytes.capacity() + r.name.capacity() + r.id.capacity())
                .sum::<usize>()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub uri: String,
    pub name: String,
    pub size: u64,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Mentions(pub Option<Arc<[Mention]>>);

impl Mention {
    pub fn link_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.uri.len() + self.name.len()
    }
}

impl Mentions {
    pub fn retained_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |all| {
            all.iter()
                .map(|m| m.link_bytes() + m.text.as_ref().map_or(0, String::len))
                .sum()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptContext {
    pub display: String,
    pub attached: Option<serde_json::Value>,
    pub retained: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Prompt {
    pub text: RequiredText<100000>,
    #[serde(skip)]
    pub command_revision: Option<u64>,
    #[serde(skip)]
    pub command: Option<CommandMark>,
    #[serde(skip)]
    pub action: Option<SessionAction>,
    #[serde(skip)]
    pub context: Option<Box<PromptContext>>,
    #[serde(skip)]
    pub resources: Resources,
    #[serde(skip)]
    pub mentions: Mentions,
    #[serde(skip)]
    pub images: PromptImages,
}

impl Prompt {
    pub fn new(field: &'static str, text: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self {
            text: RequiredText::new(field, text)?,
            context: None,
            command_revision: None,
            command: None,
            action: None,
            resources: Default::default(),
            mentions: Default::default(),
            images: Default::default(),
        })
    }
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }
    pub fn action_admitted(
        &self,
        capabilities: Option<&sage_acp_protocol::intent::CapabilitySnapshotV1>,
    ) -> bool {
        self.action.as_ref().is_none_or(|action| {
            capabilities.is_some_and(|capabilities| action.admitted_by(capabilities))
        })
    }
    pub fn retained_bytes(&self) -> usize {
        self.resources.retained_bytes()
            + self.mentions.retained_bytes()
            + self.images.retained_bytes()
            + self.as_str().len()
            + self
                .context
                .as_ref()
                .map_or(0, |context| context.retained + context.display.len())
    }
    pub fn display_text(&self) -> &str {
        self.context
            .as_ref()
            .map_or(self.as_str(), |context| context.display.as_str())
    }
    pub fn user_payload(&self) -> serde_json::Value {
        let mut payload = match self.context.as_deref() {
            Some(PromptContext {
                display,
                attached: Some(attached),
                ..
            }) => {
                serde_json::json!({ "role": "user", "text": display, "attachedContext": attached })
            }
            Some(context) => serde_json::json!({ "role": "user", "text": context.display }),
            None => serde_json::json!({ "role": "user", "text": self.as_str() }),
        };
        payload["attachments"] = self.resources.0.len().into();
        if let Some(action) = &self.action {
            payload["sessionAction"] = serde_json::json!(action);
        }
        if let Some(command) = &self.command {
            payload["command"] = serde_json::json!(command);
        }
        payload
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PromptBlocksError {
    #[error(
        "This harness does not advertise embedded-resource prompt support. Remove the file attachments or choose another harness."
    )]
    ResourcesUnsupported,
    #[error("{}", .0.message())]
    Image(crate::prompt_images::ImageRefusal),
}

impl From<crate::prompt_images::ImageRefusal> for PromptBlocksError {
    fn from(error: crate::prompt_images::ImageRefusal) -> Self {
        Self::Image(error)
    }
}

pub fn prompt_blocks(
    prompt: &Prompt,
    capabilities: Option<&sage_acp_protocol::intent::CapabilitySnapshotV1>,
) -> Result<Vec<serde_json::Value>, PromptBlocksError> {
    prompt_blocks_with_text(prompt, prompt.as_str(), capabilities)
}

pub fn prompt_blocks_with_text(
    prompt: &Prompt,
    text: &str,
    capabilities: Option<&sage_acp_protocol::intent::CapabilitySnapshotV1>,
) -> Result<Vec<serde_json::Value>, PromptBlocksError> {
    let embedded = capabilities.is_some_and(|value| value.prompt_resources);
    let mut blocks = prompt
        .resources
        .wire(text, embedded)
        .map_err(|_| PromptBlocksError::ResourcesUnsupported)?;
    let images = prompt.images.wire(capabilities)?;
    blocks.splice(1..1, images);
    blocks.extend(prompt.mentions.blocks(embedded));
    Ok(blocks)
}

pub fn is_leading_slash_command(prompt: &Prompt) -> bool {
    let trimmed = prompt.as_str().trim_start();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    if prompt.command_revision.is_some() || prompt.action.is_some() {
        return true;
    }
    let token = rest.split_whitespace().next().unwrap_or("");
    !token.is_empty()
        && !token.contains('/')
        && !token.contains('\\')
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}
