use std::collections::HashSet;

use sage_core::error::{AppError, AppResult, refuse};
use sage_domain::chat::WorkbenchTab;

use super::{MAX_RESOURCE_TABS, MAX_RESTORED_TAB_BYTES};
use crate::chat_rows::validate_chat_identifier;
use sage_acp_store::MAX_OPEN_TABS;

const MAX_PERSISTED_BROWSER_URL_BYTES: usize = 2048;

pub(crate) fn admitted_browser_url(url: &str) -> Option<&str> {
    (url.len() <= MAX_PERSISTED_BROWSER_URL_BYTES && sage_core::browser_url::admit_url(url).is_ok())
        .then_some(url)
}

pub(crate) fn admitted_owner_chat(id: &str) -> Option<&str> {
    validate_chat_identifier("Browser owner Chat ID", id)
        .is_ok()
        .then_some(id)
}

pub fn validate_tab_projection(tabs: &[WorkbenchTab]) -> AppResult<()> {
    if tabs.iter().filter(|tab| tab.kind != "chat").count() > MAX_OPEN_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_OPEN_TABS}-tab restore limit"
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
            return refuse("tab projection contains duplicate identity or position");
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
    let resource = tab.resource.as_ref();
    let repository = tab.repository.as_ref();
    let texts = [
        Some(&tab.id),
        Some(&tab.kind),
        Some(&tab.title),
        tab.status.as_ref(),
        tab.browser_url.as_ref(),
        tab.owner_chat_id.as_ref(),
        resource.map(|resource| &resource.root_id),
        resource.map(|resource| &resource.relative_path),
        repository.map(|repository| &repository.root_id),
        repository.map(|repository| &repository.relative_path),
    ];
    let diff_ref = tab
        .diff_ref
        .as_ref()
        .map_or(0, crate::workbench::diff_ref::diff_ref_projection_bytes);
    texts.into_iter().flatten().map(String::len).sum::<usize>() as i64 + diff_ref
}
