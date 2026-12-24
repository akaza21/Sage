use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRef {
    pub root_id: String,
    pub relative_path: String,
}

const UNTITLED: &str = "untitled://";

impl ResourceRef {
    /// Where this is once `from`, which is it or a folder above it, is at `to`.
    pub fn after_move(&self, from: &Self, to: &Self) -> Option<Self> {
        let rest = self.relative_path.strip_prefix(&from.relative_path)?;
        let goes_along = self.root_id == from.root_id && (rest.is_empty() || rest.starts_with('/'));
        goes_along.then(|| Self {
            root_id: to.root_id.clone(),
            relative_path: format!("{}{rest}", to.relative_path),
        })
    }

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
