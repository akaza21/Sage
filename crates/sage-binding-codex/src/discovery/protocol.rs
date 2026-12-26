use serde_json::{Map, Value, json};

use sage_acp_core::MessageFields;
use sage_acp_protocol::contract::RequiredText;
use sage_core::limits::LIMITS;

use super::{CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryModel};

const MODEL_PAGE_SIZE: usize = 32;
const MODEL_LIMIT: usize = 128;
const MODEL_RETAINED_BYTES: usize = 131_072;

pub(super) fn account(result: &Map<String, Value>) -> Option<CodexAccountSnapshot> {
    let requires_auth = result.flag("requiresOpenaiAuth")?;
    match result.get("account")? {
        Value::Null if requires_auth => Some(CodexAccountSnapshot::SignedOut),
        Value::Null => Some(CodexAccountSnapshot::ProviderManaged),
        account => match account.text("type")? {
            "chatgpt" => Some(CodexAccountSnapshot::ManagedChatgpt),
            "apiKey" => Some(CodexAccountSnapshot::ApiKey),
            _ => None,
        },
    }
}

#[derive(Default)]
pub(super) struct ModelPages {
    models: Vec<CodexDiscoveryModel>,
    cursors: Vec<RequiredText<512>>,
    pub(super) complete: bool,
}

impl ModelPages {
    pub(super) fn request(&self) -> Value {
        json!({
            "cursor": self.cursors.last().map(RequiredText::as_str),
            "limit": MODEL_PAGE_SIZE,
            "includeHidden": false
        })
    }

    pub(super) fn accept(&mut self, result: &Map<String, Value>) -> Option<()> {
        let data = result.list("data")?;
        if data.len() > MODEL_PAGE_SIZE || self.models.len() + data.len() > MODEL_LIMIT {
            return None;
        }
        for value in data {
            let value = value.as_object()?;
            if value.flag("hidden") == Some(true) {
                continue;
            }
            let model = model(value)?;
            let clashes = |known: &CodexDiscoveryModel| {
                known.id == model.id || (known.is_default && model.is_default)
            };
            if self.models.iter().any(clashes) {
                return None;
            }
            self.models.push(model);
        }
        let retained: usize = self.models.iter().map(text_bytes).sum();
        if retained > MODEL_RETAINED_BYTES {
            return None;
        }
        let next = result.get("nextCursor")?;
        if next.is_null() {
            self.complete = true;
            return (!self.models.is_empty()).then_some(());
        }
        let cursor = RequiredText::new("modelCursor", next.as_str()?).ok()?;
        let last_page = self.cursors.len() + 1 >= LIMITS.codex.model_catalog_pages as usize;
        if last_page || self.cursors.contains(&cursor) {
            return None;
        }
        self.cursors.push(cursor);
        Some(())
    }

    pub(super) fn into_content(self, account: CodexAccountSnapshot) -> CodexDiscoveryContent {
        let default = self.models.iter().find(|model| model.is_default);
        CodexDiscoveryContent {
            account,
            default_model_id: default.map(|model| model.id.clone()),
            models: self.models,
        }
    }
}

fn model(value: &Map<String, Value>) -> Option<CodexDiscoveryModel> {
    let text = |key| RequiredText::new(key, value.text(key)?).ok();
    let efforts = value.get("supportedReasoningEfforts");
    let efforts =
        efforts.and_then(|efforts| crate::incoming::parse_reasoning_efforts(efforts).ok());
    Some(CodexDiscoveryModel {
        id: text("id")?,
        name: text("displayName")?,
        is_default: value.flag("isDefault") == Some(true),
        effort_levels: (efforts.unwrap_or_default().into_iter())
            .map(|effort| effort.id)
            .collect(),
    })
}

fn text_bytes(model: &CodexDiscoveryModel) -> usize {
    let efforts = model.effort_levels.iter().map(|level| level.as_str().len());
    model.id.as_str().len() + model.name.as_str().len() + efforts.sum::<usize>()
}
