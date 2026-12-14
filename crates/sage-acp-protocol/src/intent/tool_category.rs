use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCategory {
    Read,
    Edit,
    Create,
    Delete,
    Move,
    List,
    Search,
    Execute,
    Fetch,
    WebSearch,
    ImageView,
    Think,
    SwitchMode,
    Mcp,
    Extension,
    Subagent,
    Other,
}

impl ToolCategory {
    pub fn from_wire(value: &str) -> Self {
        match value {
            "read" | "file" => Self::Read,
            "edit" | "diff" => Self::Edit,
            "create" => Self::Create,
            "delete" => Self::Delete,
            "move" => Self::Move,
            "list" | "listFiles" | "list_files" => Self::List,
            "search" => Self::Search,
            "execute" | "command" => Self::Execute,
            "fetch" | "web" => Self::Fetch,
            "webSearch" => Self::WebSearch,
            "imageView" => Self::ImageView,
            "think" => Self::Think,
            "switchMode" | "switch_mode" => Self::SwitchMode,
            "mcp" => Self::Mcp,
            "extension" => Self::Extension,
            "subagent" => Self::Subagent,
            _ => Self::Other,
        }
    }
}

impl<'de> Deserialize<'de> for ToolCategory {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = std::borrow::Cow::<'de, str>::deserialize(deserializer)?;
        Ok(Self::from_wire(value.as_ref()))
    }
}
