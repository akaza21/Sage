use std::collections::HashSet;

use sage_core::error::{AppError, AppResult};
use sage_domain::chat::WorkbenchTab;

use super::{MAX_RESOURCE_TABS, MAX_RESTORED_TAB_BYTES};
use sage_acp_store::persisted_limits::MAX_RESTORED_TABS;

const MAX_PERSISTED_BROWSER_URL_BYTES: usize = 2048;

pub(super) fn restored_browser_url(
    kind: &str,
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    if kind != "browser" {
        return None;
    }
    metadata
        .get("browserUrl")
        .and_then(|value| value.as_str())
        .filter(|url| {
            url.len() <= MAX_PERSISTED_BROWSER_URL_BYTES
                && crate::workbench::browser_url::admit_url(url).is_ok()
        })
        .map(str::to_owned)
}

pub(super) fn restored_owner_chat_id(
    kind: &str,
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    if kind != "browser" {
        return None;
    }
    metadata
        .get("ownerChatId")
        .and_then(|value| value.as_str())
        .filter(|id| {
            crate::chat::lifecycle::validate_chat_identifier("Browser owner Chat ID", id).is_ok()
        })
        .map(str::to_owned)
}

pub fn validate_tab_projection(tabs: &[WorkbenchTab]) -> AppResult<()> {
    if tabs.len() > MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_RESTORED_TABS}-tab restore limit"
        )));
    }
    let resource_count = tabs
        .iter()
        .filter(|tab| tab.kind == "file" || tab.kind == "diff")
        .count();
    if resource_count > MAX_RESOURCE_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_RESOURCE_TABS}-resource-tab restore limit"
        )));
    }
    let mut ids = HashSet::new();
    let mut positions = HashSet::new();
    let mut bytes = 0_i64;
    for tab in tabs {
        if !ids.insert(tab.id.as_str()) || !positions.insert(tab.position) {
            return Err(AppError::InvalidRequest(
                "tab projection contains duplicate identity or position".into(),
            ));
        }
        bytes = bytes.saturating_add(tab_projection_bytes(tab));
    }
    if bytes > MAX_RESTORED_TAB_BYTES {
        return Err(AppError::ResourceLimit(
            "tab projection exceeds its metadata byte limit".into(),
        ));
    }
    Ok(())
}

pub fn tab_projection_bytes(tab: &WorkbenchTab) -> i64 {
    let resource_bytes = tab.resource.as_ref().map_or(0, |resource| {
        resource
            .root_id
            .len()
            .saturating_add(resource.relative_path.len())
    });
    let repository_bytes = tab.repository.as_ref().map_or(0, |repository| {
        repository
            .root_id
            .len()
            .saturating_add(repository.relative_path.len())
    });
    let diff_ref_bytes = tab
        .diff_ref
        .as_ref()
        .map(crate::workbench::diff_ref::diff_ref_projection_bytes)
        .unwrap_or(0) as usize;
    tab.id
        .len()
        .saturating_add(tab.kind.len())
        .saturating_add(tab.title.len())
        .saturating_add(tab.status.as_deref().map_or(0, str::len))
        .saturating_add(tab.browser_url.as_deref().map_or(0, str::len))
        .saturating_add(tab.owner_chat_id.as_deref().map_or(0, str::len))
        .saturating_add(resource_bytes)
        .saturating_add(repository_bytes)
        .saturating_add(diff_ref_bytes) as i64
}
