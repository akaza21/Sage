use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitFileMutationAction {
    Stage,
    Unstage,
    Discard,
    KeepOurs,
    KeepTheirs,
    MarkResolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrashResourceKind {
    File,
    EmptyFolder,
}
