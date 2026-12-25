use sage_core::artifacts::ArtifactKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStreamEventV1 {
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ArtifactKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_block_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_section_offset: Option<usize>,
    pub streaming: bool,
    pub open: bool,
}
