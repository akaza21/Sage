use std::sync::Arc;

use sage_acp_protocol::contract::{ContractError, RequiredText};
use serde::{Deserialize, Serialize};

use crate::acp::core::{
    command_list::CommandMark, prompt_images::PromptImages, session_action::SessionAction,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resource {
    pub id: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resources(pub Arc<Vec<Resource>>);
impl Default for Resources {
    fn default() -> Self {
        static EMPTY: std::sync::OnceLock<Arc<Vec<Resource>>> = std::sync::OnceLock::new();
        Self(Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new()))))
    }
}
impl Resources {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<Resource>()
            + self
                .0
                .iter()
                .map(|r| r.bytes.capacity() + r.name.capacity() + r.id.capacity())
                .sum::<usize>()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mention {
    pub(crate) uri: String,
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Mentions(pub(crate) Option<Arc<[Mention]>>);

impl Mention {
    pub(crate) fn link_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.uri.len() + self.name.len()
    }
}

impl Mentions {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |all| {
            all.iter()
                .map(|m| m.link_bytes() + m.text.as_ref().map_or(0, String::len))
                .sum()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptContext {
    pub(crate) display: String,
    pub(crate) attached: Option<serde_json::Value>,
    pub(crate) retained: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Prompt {
    pub(crate) text: RequiredText<100000>,
    #[serde(skip)]
    pub(crate) command_revision: Option<u64>,
    #[serde(skip)]
    pub(crate) command: Option<CommandMark>,
    #[serde(skip)]
    pub(crate) action: Option<SessionAction>,
    #[serde(skip)]
    pub(crate) context: Option<Box<PromptContext>>,
    #[serde(skip)]
    pub(crate) resources: Resources,
    #[serde(skip)]
    pub(crate) mentions: Mentions,
    #[serde(skip)]
    pub(crate) images: PromptImages,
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
    pub(crate) fn action_admitted(
        &self,
        capabilities: Option<&sage_acp_protocol::intent::CapabilitySnapshotV1>,
    ) -> bool {
        self.action.as_ref().is_none_or(|action| {
            capabilities.is_some_and(|capabilities| action.admitted_by(capabilities))
        })
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        self.resources.retained_bytes()
            + self.mentions.retained_bytes()
            + self.images.retained_bytes()
            + self.as_str().len()
            + self
                .context
                .as_ref()
                .map_or(0, |context| context.retained + context.display.len())
    }
    pub(crate) fn display_text(&self) -> &str {
        self.context
            .as_ref()
            .map_or(self.as_str(), |context| context.display.as_str())
    }
    pub(crate) fn user_payload(&self) -> serde_json::Value {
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
