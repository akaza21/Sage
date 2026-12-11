use sage_core::error::{AppError, AppResult};

use sage_acp_protocol::file_diff::DiffRef;
use sage_domain::{chat::WorkbenchTab, resource::ResourceRef};

const FORBIDDEN_SNAPSHOT_KEYS: &[&str] = &[
    "oldText",
    "newText",
    "old_text",
    "new_text",
    "oldBytes",
    "newBytes",
    "old_blob",
    "new_blob",
    "oldBlob",
    "newBlob",
    "contentDigest",
    "content_digest",
    "snapshot",
    "snapshotRevision",
    "snapshot_revision",
    "pairState",
    "pair_available",
    "resourcePath",
];

pub(crate) fn diff_ref_projection_bytes(reference: &DiffRef) -> i64 {
    (reference.project_id.len()
        + reference.chat_id.len()
        + reference.session_id.len()
        + reference.turn_id.len()
        + reference.item_id.len()
        + reference.root_id.len()
        + reference.relative_path.len()
        + reference.content_digest.len()
        + reference.runtime_epoch.to_string().len()
        + reference.snapshot_revision.to_string().len()
        + 8) as i64
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::InvalidRequest(message.into())
}

fn validate_owned_ref(project_id: &str, reference: &DiffRef) -> AppResult<()> {
    reference.validate().map_err(|error| {
        invalid(format!(
            "persisted snapshot reference is {}: {}",
            match error {
                sage_acp_protocol::file_diff::SnapshotReadError::Unavailable => "unavailable",
                sage_acp_protocol::file_diff::SnapshotReadError::Stale => "stale",
                sage_acp_protocol::file_diff::SnapshotReadError::Corrupt => "corrupt",
                sage_acp_protocol::file_diff::SnapshotReadError::Forbidden => "forbidden",
            },
            error.message()
        ))
    })?;
    if reference.project_id != project_id {
        return Err(invalid(
            "persisted snapshot reference project does not match its tab project",
        ));
    }
    Ok(())
}

pub(crate) fn validate_diff_ref_for_persist(project_id: &str, tab: &WorkbenchTab) -> AppResult<()> {
    let Some(reference) = tab.diff_ref.as_ref() else {
        return Ok(());
    };
    if tab.kind != "diff" {
        return Err(invalid("only Diff tabs may carry a snapshot reference"));
    }
    if tab.repository.is_some() {
        return Err(invalid("snapshot Diff tabs require no Git repository"));
    }
    let Some(resource) = tab.resource.as_ref() else {
        return Err(invalid("snapshot Diff tabs require a resource identity"));
    };
    if reference.root_id != resource.root_id || reference.relative_path != resource.relative_path {
        return Err(invalid(
            "persisted snapshot reference does not match its tab resource",
        ));
    }
    validate_owned_ref(project_id, reference)
}

pub(crate) fn parse_diff_ref_from_metadata(
    project_id: &str,
    kind: &str,
    resource: Option<&ResourceRef>,
    repository: Option<&sage_domain::repository::RepositoryRef>,
    object: &serde_json::Map<String, serde_json::Value>,
) -> AppResult<Option<DiffRef>> {
    for key in FORBIDDEN_SNAPSHOT_KEYS {
        if object.contains_key(*key) {
            return Err(invalid("persisted tab contains raw snapshot text metadata"));
        }
    }
    let Some(raw) = object.get("diffRef") else {
        return Ok(None);
    };
    let reference: DiffRef =
        serde_json::from_value(raw.clone()).map_err(|error| invalid(error.to_string()))?;
    if kind != "diff" {
        return Err(invalid("only Diff tabs may carry a snapshot reference"));
    }
    if repository.is_some() {
        return Err(invalid("snapshot Diff tabs require no Git repository"));
    }
    let Some(resource) = resource else {
        return Err(invalid("snapshot Diff tabs require a resource identity"));
    };
    if reference.root_id != resource.root_id || reference.relative_path != resource.relative_path {
        return Err(invalid(
            "persisted snapshot reference does not match its tab resource",
        ));
    }
    validate_owned_ref(project_id, &reference)?;
    Ok(Some(reference))
}
