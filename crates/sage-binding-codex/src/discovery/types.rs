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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexDiscoveryContent {
    pub account: CodexAccountSnapshot,
    pub models: Vec<CodexDiscoveryModel>,
    pub default_model_id: Option<RequiredText<512>>,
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
