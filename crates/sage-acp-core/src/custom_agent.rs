use serde::{Deserialize, Serialize};

pub const MAX_CUSTOM_ACP_AGENTS: usize = 4;
const ID_PREFIX: &str = "custom-acp-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomAcpAgent {
    pub id: String,
    pub name: String,
    pub executable: String,
    pub args: Vec<String>,
    /// Variable names an agent was saved with before every agent got the whole environment. They
    /// only stay part of its binding, so its saved chats continue.
    pub saved_env_names: Vec<String>,
}

pub fn custom_acp_number(id: &str) -> Option<u32> {
    let digits = id.strip_prefix(ID_PREFIX)?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|number| *number >= 1)
}

pub fn custom_acp_id(number: u32) -> String {
    format!("{ID_PREFIX}{number}")
}
