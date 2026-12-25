use std::collections::HashSet;

use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::query::Query;
use serde_json::{Map, Value, json};

use crate::{
    chat_rows::{attach_chat_tab_in, chat_title},
    workbench::restore::{
        ALLOWED_TAB_KINDS, admitted_browser_url, admitted_owner_chat,
        validate_layout_tab_repository, validate_resource_for_project, validate_root_membership,
        validate_tab_projection,
    },
};
use sage_domain::chat::ProjectLayoutRequest;

pub(crate) mod bootstrap;
pub(crate) mod harness_catalog;
pub(crate) mod store;

#[cfg(test)]
use self::store::WorkbenchStore;

use sage_acp_store::MAX_RESTORED_TABS;

pub(crate) fn persist_layout_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &ProjectLayoutRequest,
) -> AppResult<()> {
    validate_layout(transaction, request)?;
    crate::side_chat_storage::validate_layout(transaction, request)?;
    let now = now_millis();
    transaction.run(
        "UPDATE workbench_tabs SET position=-position-1 WHERE project_id=?1",
        [&request.project_id],
    )?;
    for tab in &request.tabs {
        let title = if tab.kind == "chat" {
            chat_title(
                transaction,
                &request.project_id,
                &tab.id,
                "Chat tab does not reference an existing durable Chat",
            )?
        } else {
            tab.title.clone()
        };
        let metadata: Map<String, Value> = [
            ("resource", json!(tab.resource)),
            ("repository", json!(tab.repository)),
            ("diffRef", json!(tab.diff_ref)),
            (
                "browserUrl",
                json!(tab.browser_url.as_deref().and_then(admitted_browser_url)),
            ),
            (
                "ownerChatId",
                json!(tab.owner_chat_id.as_deref().and_then(admitted_owner_chat)),
            ),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        transaction.run(
            "INSERT INTO workbench_tabs
             (id, project_id, kind, title, position, pinned, dirty, status,
              metadata_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(id) DO UPDATE SET
               kind = excluded.kind,
               title = excluded.title,
               position = excluded.position,
               pinned = excluded.pinned,
               dirty = excluded.dirty,
               status = excluded.status,
               metadata_json = CASE WHEN json_extract(workbench_tabs.metadata_json,'$.parentChatId') IS NOT NULL THEN workbench_tabs.metadata_json ELSE excluded.metadata_json END,
               updated_at = excluded.updated_at",
            params![
                tab.id,
                request.project_id,
                tab.kind,
                title,
                tab.position,
                i64::from(tab.pinned),
                i64::from(tab.dirty),
                tab.status,
                Value::Object(metadata).to_string(),
                now
            ],
        )?;
        if tab.kind == "chat" {
            attach_chat_tab_in(transaction, &request.project_id, &tab.id, now)?;
        } else {
            transaction.run(
                "DELETE FROM chat_tabs WHERE project_id=?1 AND tab_id=?2",
                params![request.project_id, tab.id],
            )?;
        }
    }
    let retained: HashSet<_> = request.tabs.iter().map(|tab| tab.id.as_str()).collect();
    let existing = transaction.rows(
        "SELECT id FROM workbench_tabs WHERE project_id = ?1
             ORDER BY id LIMIT ?2",
        params![request.project_id, MAX_RESTORED_TABS as i64 + 1],
        |row| row.get::<_, String>(0),
    )?;
    if existing.len() > MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "persisted project exceeds its {MAX_RESTORED_TABS}-tab limit"
        )));
    }
    for stale_id in existing
        .into_iter()
        .filter(|id| !retained.contains(id.as_str()))
    {
        transaction.run(
            "DELETE FROM chat_tabs WHERE project_id=?1 AND tab_id=?2",
            params![request.project_id, stale_id],
        )?;
        transaction.run(
            "DELETE FROM workbench_tabs
             WHERE project_id = ?1 AND id = ?2",
            params![request.project_id, stale_id],
        )?;
    }
    transaction.run(
        "INSERT INTO project_layouts
         (project_id, active_tab_id, selected_root_id,
          selected_relative_path, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id) DO UPDATE SET
           active_tab_id = excluded.active_tab_id,
           selected_root_id = excluded.selected_root_id,
           selected_relative_path = excluded.selected_relative_path,
           updated_at = excluded.updated_at",
        params![
            request.project_id,
            request.active_tab_id,
            request.selected_root_id,
            request
                .selected_resource
                .as_ref()
                .map(|resource| resource.relative_path.as_str()),
            now
        ],
    )?;
    Ok(())
}

pub(crate) fn validate_layout(
    transaction: &rusqlite::Transaction<'_>,
    request: &ProjectLayoutRequest,
) -> AppResult<()> {
    if request.tabs.len() > MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project layout may contain at most {MAX_RESTORED_TABS} tabs"
        )));
    }
    validate_tab_projection(&request.tabs)?;
    let mut ids = HashSet::new();
    let mut positions = HashSet::new();
    for tab in &request.tabs {
        if tab.position < 0 || !ids.insert(tab.id.as_str()) || !positions.insert(tab.position) {
            return Err(AppError::InvalidRequest(
                "project layout contains duplicate tab identity or position".into(),
            ));
        }
        let existing_owner = transaction.maybe(
            "SELECT project_id FROM workbench_tabs WHERE id = ?1",
            [&tab.id],
            |row| row.get::<_, String>(0),
        )?;
        if existing_owner
            .as_deref()
            .is_some_and(|owner| owner != request.project_id)
        {
            return Err(AppError::InvalidRequest(
                "tab identity already belongs to another project".into(),
            ));
        }
        if !ALLOWED_TAB_KINDS.contains(&tab.kind.as_str()) {
            return Err(AppError::InvalidRequest(
                "project layout contains an unsupported tab kind".into(),
            ));
        }
        if tab.kind != "browser" && (tab.browser_url.is_some() || tab.owner_chat_id.is_some()) {
            return Err(AppError::InvalidRequest(
                "only Browser tabs may carry a persisted browser URL or owner chat.".into(),
            ));
        }
        if let Some(resource) = &tab.resource {
            if tab.kind != "file" && tab.kind != "diff" {
                return Err(AppError::InvalidRequest(
                    "only File and Diff tabs may carry a resource".into(),
                ));
            }
            validate_resource_for_project(
                transaction,
                &request.project_id,
                &resource.root_id,
                &resource.relative_path,
            )?;
        } else if tab.kind == "file" || tab.kind == "diff" {
            return Err(AppError::InvalidRequest(
                "File and Diff tabs require a resource identity".into(),
            ));
        }
        validate_layout_tab_repository(
            transaction,
            &request.project_id,
            &tab.kind,
            tab.resource.as_ref(),
            tab.repository.as_ref(),
        )?;
        crate::workbench::diff_ref::validate_diff_ref(&request.project_id, tab)?;
    }
    if request
        .active_tab_id
        .as_ref()
        .is_some_and(|id| !ids.contains(id.as_str()))
    {
        return Err(AppError::InvalidRequest(
            "active tab is absent from the persisted layout".into(),
        ));
    }
    if let Some(root_id) = &request.selected_root_id {
        validate_root_membership(transaction, &request.project_id, root_id)?;
    }
    if let Some(resource) = &request.selected_resource {
        validate_resource_for_project(
            transaction,
            &request.project_id,
            &resource.root_id,
            &resource.relative_path,
        )?;
        if request.selected_root_id.as_deref() != Some(resource.root_id.as_str()) {
            return Err(AppError::InvalidRequest(
                "selected resource and selected root do not match".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
