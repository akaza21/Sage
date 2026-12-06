use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

pub type TitleSettings = Arc<dyn Fn() -> Option<TitlePreferences> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TitlePreferences {
    pub enabled: bool,
    #[serde(default)]
    pub model_overrides: BTreeMap<String, String>,
}

impl Default for TitlePreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            model_overrides: BTreeMap::new(),
        }
    }
}

impl TitlePreferences {
    pub fn model_for_binding(&self, binding_id: &str) -> Option<&str> {
        let harness = match binding_id {
            "claude-code-sdk" => "claude-code",
            "codex-app-server" => "codex",
            "pi-rpc" => "pi",
            other => other,
        };
        self.model_overrides
            .get(harness)
            .or_else(|| self.model_overrides.get(binding_id))
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}
