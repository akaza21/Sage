use sage_core::error::{AppError, AppResult};
use sage_domain::file_operations::RenameProjectFileRequest;

pub(super) const MAX_JAVASCRIPT_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_FILE_RENAME_ID_BYTES: usize = 512;

pub(super) fn validate_request(request: &RenameProjectFileRequest) -> AppResult<()> {
    validate_request_id("Project ID", &request.project_id)?;
    validate_request_id("root ID", &request.source.root_id)?;
    if request.current_layout.project_id != request.project_id {
        return Err(AppError::InvalidRequest(
            "file rename layout does not belong to the requested Project".into(),
        ));
    }
    if request.project_generation > MAX_JAVASCRIPT_SAFE_INTEGER
        || request.expected_transition_epoch > MAX_JAVASCRIPT_SAFE_INTEGER
    {
        return Err(AppError::InvalidRequest(
            "file rename intent metadata is outside the safe integer range".into(),
        ));
    }
    Ok(())
}

fn validate_request_id(label: &str, value: &str) -> AppResult<()> {
    if value.is_empty()
        || value.len() > MAX_FILE_RENAME_ID_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(AppError::InvalidRequest(format!(
            "{label} must be 1-{MAX_FILE_RENAME_ID_BYTES} UTF-8 bytes without control characters"
        )));
    }
    Ok(())
}
