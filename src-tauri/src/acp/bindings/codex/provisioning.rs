use std::path::PathBuf;

use sage_acp_protocol::pinned_codex_version;
use serde::{Deserialize, Serialize};

const STAGE_NAME: &str = concat!(".sage-codex-", pinned_codex_version!(), "-stage");

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

mod helper;

#[cfg(windows)]
pub(crate) use helper::{
    HelperOperation, execute_boundary_publication, execute_boundary_recover,
    execute_boundary_remove, execute_boundary_update, helper_operation,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HandoffFile {
    relative_path: PathBuf,
    sha256: String,
    byte_len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AclPlan {
    owner: String,
    protected_dacl: bool,
    system_access_mask: u32,
    administrators_access_mask: u32,
    current_user_access_mask: u32,
    inheritance_flags: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HandoffPayload {
    schema_version: u8,
    binding_id: String,
    runtime_version: String,
    creation_nonce: String,
    source_proof_sha256: String,
    aggregate_byte_len: u64,
    files: Vec<HandoffFile>,
    package_target: PathBuf,
    state_target: PathBuf,
    current_user_sid_hex: String,
    package_acl: AclPlan,
    state_acl: AclPlan,
    acl_application_status: String,
    publish_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SealedHandoff {
    payload: HandoffPayload,
    payload_sha256: String,
}
