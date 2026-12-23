use serde::{Deserialize, Serialize};

use crate::{chat::ProjectLayoutRequest, resource::ResourceRef};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameProjectFileRequest {
    pub project_id: String,
    pub project_generation: u64,
    pub expected_transition_epoch: u64,
    pub source: ResourceRef,
    pub basename: String,
    pub current_layout: ProjectLayoutRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrashResourceKind {
    File,
    EmptyFolder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrashProjectResourceRequest {
    pub project_id: String,
    pub project_generation: u64,
    pub expected_transition_epoch: u64,
    pub source: ResourceRef,
    pub kind: TrashResourceKind,
    pub current_layout: ProjectLayoutRequest,
}
