use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRef {
    pub root_id: String,
    pub relative_path: String,
}

const UNTITLED: &str = "untitled://";

impl ResourceRef {
    pub fn untitled(root_id: String, number: usize) -> Self {
        Self {
            root_id,
            relative_path: format!("{UNTITLED}Untitled-{number}"),
        }
    }

    pub fn is_untitled(&self) -> bool {
        self.relative_path.starts_with(UNTITLED)
    }

    pub fn shown_path(&self) -> &str {
        let path = &self.relative_path;
        path.strip_prefix(UNTITLED).unwrap_or(path)
    }
}
