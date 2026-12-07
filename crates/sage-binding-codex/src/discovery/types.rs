use serde::{Deserialize, Serialize};

use sage_acp_protocol::{contract::RequiredText, intent::ModelId};
use sage_domain::harness::ModelOption;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexAccountSnapshot {
    ManagedChatgpt,
    ApiKey,
    ProviderManaged,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexModelSnapshot {
    pub id: RequiredText<512>,
    pub name: RequiredText<512>,
    pub is_default: bool,
    pub effort_levels: Vec<RequiredText<512>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexDiscoveryContent {
    pub account: CodexAccountSnapshot,
    pub models: Vec<CodexModelSnapshot>,
    pub default_model_id: Option<RequiredText<512>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProtocolProgress {
    More,
    AwaitingAccount,
    Complete(CodexDiscoveryContent),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexDiscoveryError {
    #[error("Codex discovery protocol failed")]
    Protocol,
    #[error("Codex account is outside the admitted managed ChatGPT policy")]
    AccountPolicy,
    #[error("Codex model catalog violates its bounded schema")]
    ModelCatalog,
    #[error("Codex returned an empty model catalog")]
    EmptyCatalog,
    #[error("Codex model pagination repeated a cursor")]
    CursorLoop,
    #[error("Codex model pagination exceeded four pages")]
    PageLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexDiscoveryModel {
    pub id: ModelId,
    pub name: RequiredText<512>,
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_levels: Vec<RequiredText<512>>,
}

impl From<&CodexModelSnapshot> for CodexDiscoveryModel {
    fn from(model: &CodexModelSnapshot) -> Self {
        Self {
            id: model.id.clone(),
            name: model.name.clone(),
            is_default: model.is_default,
            effort_levels: model.effort_levels.clone(),
        }
    }
}

impl From<&CodexDiscoveryModel> for ModelOption {
    fn from(model: &CodexDiscoveryModel) -> Self {
        Self {
            id: model.id.as_str().to_owned(),
            name: model.name.as_str().to_owned(),
            description: None,
            is_default: Some(model.is_default),
            context_window: None,
            effort_levels: (!model.effort_levels.is_empty()).then(|| {
                model
                    .effort_levels
                    .iter()
                    .map(|level| level.as_str().to_owned())
                    .collect()
            }),
        }
    }
}
