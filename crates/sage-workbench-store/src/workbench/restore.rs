use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, params};
use sage_db::error::SqliteResultExt;

pub(crate) mod tab_projection;
mod tab_repository;
use sage_core::error::{AppError, AppResult};

use sage_domain::{chat::WorkbenchTab, repository::RepositoryRef, resource::ResourceRef};
use sage_project::RootRecord;
use sage_workspace::{Workspace, validate_contract_path};

pub(crate) use tab_projection::validate_tab_projection;
pub(crate) use tab_repository::{
    validate_layout_tab_repository, validate_root_membership, validate_tab_repository,
};

use sage_acp_store::MAX_RESTORED_TABS;
pub const MAX_RESOURCE_TABS: usize = 32;
pub const MAX_RESTORED_TAB_BYTES: i64 = 2 * 1024 * 1024;
const MAX_LAYOUT_SELECTION_BYTES: i64 = 64 * 1024;
const ALLOWED_TAB_KINDS: &[&str] = &[
    "chat", "file", "diff", "terminal", "search", "problems", "output", "settings", "browser",
];

pub(crate) struct RestoredLayout {
    pub tabs: Vec<WorkbenchTab>,
    pub active_tab_id: Option<String>,
    pub selected_root_id: Option<String>,
    pub selected_resource: Option<ResourceRef>,
}

pub(crate) fn restore_layout(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &[RootRecord],
) -> AppResult<RestoredLayout> {
    let root_map = roots
        .iter()
        .map(|root| (root.id.as_str(), root))
        .collect::<HashMap<_, _>>();
    let tabs = load_tabs(connection, project_id, &root_map)?;
    let selection_bytes: i64 = connection
        .query_row(
            "SELECT COALESCE(
               length(CAST(active_tab_id AS BLOB)), 0
             ) + COALESCE(
               length(CAST(selected_root_id AS BLOB)), 0
             ) + COALESCE(
               length(CAST(selected_relative_path AS BLOB)), 0
             )
             FROM project_layouts WHERE project_id = ?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .unwrap_or(0);
    if selection_bytes > MAX_LAYOUT_SELECTION_BYTES {
        return Err(AppError::ResourceLimit(
            "persisted layout selection exceeds its byte limit".into(),
        ));
    }
    let (configured_tab, configured_root, selected_relative_path) = connection
        .query_row(
            "SELECT active_tab_id, selected_root_id, selected_relative_path
             FROM project_layouts WHERE project_id = ?1",
            [project_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .db()?
        .unwrap_or((None, None, None));
    let active_tab_id = configured_tab
        .filter(|id| tabs.iter().any(|tab| &tab.id == id))
        .or_else(|| tabs.first().map(|tab| tab.id.clone()));
    let configured_root_valid = configured_root
        .as_deref()
        .is_some_and(|root_id| root_map.contains_key(root_id));
    let selected_root_id = configured_root
        .filter(|root_id| root_map.contains_key(root_id.as_str()))
        .or_else(|| roots.first().map(|root| root.id.clone()));
    let selected_resource = if configured_root_valid {
        selected_root_id
            .as_ref()
            .zip(selected_relative_path)
            .and_then(|(root_id, relative_path)| {
                let resource = ResourceRef {
                    root_id: root_id.clone(),
                    relative_path,
                };
                validate_resource_metadata(root_map[root_id.as_str()], &resource)
                    .is_ok()
                    .then_some(resource)
            })
    } else {
        None
    };
    Ok(RestoredLayout {
        tabs,
        active_tab_id,
        selected_root_id,
        selected_resource,
    })
}

pub(crate) fn validate_resource_for_project(
    connection: &rusqlite::Connection,
    project_id: &str,
    resource: &ResourceRef,
) -> AppResult<()> {
    let root = connection
        .query_row(
            "SELECT id, project_id, absolute_path, ordinal
             FROM project_roots WHERE id = ?1 AND project_id = ?2",
            params![resource.root_id, project_id],
            |row| {
                Ok(RootRecord {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    absolute_path: row.get::<_, String>(2)?.into(),
                    ordinal: row.get(3)?,
                })
            },
        )
        .optional()
        .db()?
        .ok_or_else(|| {
            AppError::InvalidRequest("layout resource root does not belong to its project".into())
        })?;
    validate_resource_metadata(&root, resource)
}

fn load_tabs(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &HashMap<&str, &RootRecord>,
) -> AppResult<Vec<WorkbenchTab>> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM (
           SELECT 1 FROM workbench_tabs
           WHERE project_id = ?1 LIMIT ?2
         )",
            params![project_id, MAX_RESTORED_TABS as i64 + 1],
            |row| row.get(0),
        )
        .db()?;
    if count > MAX_RESTORED_TABS as i64 {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_RESTORED_TABS}-tab restore limit"
        )));
    }
    let bytes: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(
           length(CAST(id AS BLOB)) + length(CAST(kind AS BLOB))
           + length(CAST(title AS BLOB)) + length(CAST(metadata_json AS BLOB))
           + COALESCE(length(CAST(status AS BLOB)), 0)
         ), 0)
         FROM workbench_tabs WHERE project_id = ?1",
            [project_id],
            |row| row.get(0),
        )
        .db()?;
    if bytes > MAX_RESTORED_TAB_BYTES {
        return Err(AppError::ResourceLimit(
            "persisted tabs exceed restore count or byte limits".into(),
        ));
    }
    let mut statement = connection
        .prepare(&format!(
        "SELECT w.id, w.kind, w.title, w.position, w.pinned, w.dirty, w.status, w.metadata_json,
                CASE
                  WHEN w.kind = 'chat' THEN COALESCE(c.updated_at, w.updated_at)
                  ELSE w.updated_at
                END,
                CASE WHEN w.kind = 'chat' THEN {} END
         FROM workbench_tabs w
         LEFT JOIN chat_tabs ct ON ct.project_id = w.project_id AND ct.tab_id = w.id
         LEFT JOIN chats c ON c.project_id = ct.project_id AND c.id = ct.chat_id
         WHERE w.project_id = ?1
         ORDER BY w.position LIMIT ?2",
        crate::chat_queries::CHAT_FINISHED_AT
    ))
        .db()?;
    let rows = statement
        .query_map(params![project_id, MAX_RESTORED_TABS as i64 + 1], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<i64>>(9)?,
            ))
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if rows.len() > MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_RESTORED_TABS}-tab restore limit"
        )));
    }
    let mut ids = HashSet::new();
    let mut positions = HashSet::new();
    let tabs = rows
        .into_iter()
        .map(
            |(
                id,
                kind,
                title,
                position,
                pinned,
                dirty,
                status,
                metadata,
                updated_at,
                finished_at,
            )| {
                if !ids.insert(id.clone()) || !positions.insert(position) {
                    return Err(AppError::InvalidRequest(
                        "persisted layout contains duplicate tab identity or position".into(),
                    ));
                }
                if !ALLOWED_TAB_KINDS.contains(&kind.as_str()) {
                    return Err(AppError::InvalidRequest(format!(
                        "persisted tab has unsupported kind {kind}"
                    )));
                }
                let metadata: serde_json::Value = serde_json::from_str(&metadata)
                    .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
                let object = metadata.as_object().ok_or_else(|| {
                    AppError::InvalidRequest("persisted tab metadata is not an object".into())
                })?;
                if object.contains_key("resourcePath") {
                    return Err(AppError::InvalidRequest(
                        "persisted tab contains legacy resource metadata".into(),
                    ));
                }
                let resource = object
                    .get("resource")
                    .cloned()
                    .map(serde_json::from_value::<ResourceRef>)
                    .transpose()
                    .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
                let repository = object
                    .get("repository")
                    .cloned()
                    .map(serde_json::from_value::<RepositoryRef>)
                    .transpose()
                    .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
                let diff_ref = crate::workbench::diff_ref::parse_diff_ref_from_metadata(
                    project_id,
                    kind.as_str(),
                    resource.as_ref(),
                    repository.as_ref(),
                    object,
                )?;
                validate_tab_repository(&kind, resource.as_ref(), repository.as_ref())?;
                if let Some(repository) = &repository {
                    let root = roots.get(repository.root_id.as_str()).ok_or_else(|| {
                        AppError::InvalidRequest(
                            "persisted tab repository root is foreign to its project".into(),
                        )
                    })?;
                    if !repository.relative_path.is_empty() {
                        validate_resource_metadata(
                            root,
                            &ResourceRef {
                                root_id: repository.root_id.clone(),
                                relative_path: repository.relative_path.clone(),
                            },
                        )?;
                    }
                }
                if kind == "file" || kind == "diff" {
                    let resource = resource.as_ref().ok_or_else(|| {
                        AppError::InvalidRequest(
                            "persisted File and Diff tabs require a resource".into(),
                        )
                    })?;
                    let root = roots.get(resource.root_id.as_str()).ok_or_else(|| {
                        AppError::InvalidRequest(
                            "persisted tab resource root is foreign to its project".into(),
                        )
                    })?;
                    validate_resource_metadata(root, resource)?;
                } else if resource.is_some() {
                    return Err(AppError::InvalidRequest(
                        "only persisted File and Diff tabs may carry a resource".into(),
                    ));
                }
                let browser_url = tab_projection::restored_browser_url(&kind, object);
                let owner_chat_id = tab_projection::restored_owner_chat_id(&kind, object);
                let restored_status = (kind == "browser").then(|| "closed".into()).or(status);
                Ok(WorkbenchTab {
                    id,
                    kind,
                    title,
                    position,
                    pinned,
                    dirty,
                    status: restored_status,
                    updated_at: admit_tab_updated_at(updated_at),
                    finished_at: admit_tab_updated_at(finished_at),
                    resource,
                    repository,
                    diff_ref,
                    browser_url,
                    owner_chat_id,
                })
            },
        )
        .collect::<AppResult<Vec<_>>>()?;
    validate_tab_projection(&tabs)?;
    let tabs = prune_missing_clean_file_tabs(connection, project_id, roots, tabs)?;
    Ok(tabs)
}

fn prune_missing_clean_file_tabs(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &HashMap<&str, &RootRecord>,
    tabs: Vec<WorkbenchTab>,
) -> AppResult<Vec<WorkbenchTab>> {
    if !tabs.iter().any(|tab| tab.kind == "file" && !tab.dirty) {
        return Ok(tabs);
    }
    let mut statement = connection
        .prepare("SELECT root_id, relative_path FROM editor_buffers WHERE project_id = ?1")
        .db()?;
    let buffered: HashSet<(String, String)> = statement
        .query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .db()?
        .collect::<Result<HashSet<_>, _>>()
        .db()?;
    let mut workspaces: HashMap<&str, Option<Workspace>> = HashMap::new();
    let mut retained = Vec::with_capacity(tabs.len());
    for tab in tabs {
        if tab.kind == "file"
            && !tab.dirty
            && let Some(resource) = tab.resource.as_ref()
            && !buffered.contains(&(resource.root_id.clone(), resource.relative_path.clone()))
            && let Some(root) = roots.get(resource.root_id.as_str())
        {
            let workspace = workspaces.entry(root.id.as_str()).or_insert_with(|| {
                Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path)
                    .ok()
            });
            if let Some(workspace) = workspace.as_ref()
                && matches!(
                    workspace.root().join(&resource.relative_path).try_exists(),
                    Ok(false)
                )
            {
                continue;
            }
        }
        retained.push(tab);
    }
    Ok(retained)
}

fn admit_tab_updated_at(value: Option<i64>) -> Option<i64> {
    value.filter(|stamp| *stamp > 0)
}

fn validate_resource_metadata(root: &RootRecord, resource: &ResourceRef) -> AppResult<()> {
    validate_contract_path(&resource.relative_path, false)?;
    let Ok(workspace) =
        Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path)
    else {
        return Ok(());
    };
    if workspace
        .root()
        .join(&resource.relative_path)
        .try_exists()?
    {
        workspace.validate_resource(resource, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestProject, find_tab, new_tab};
    use crate::workbench::persistence::store::WorkbenchStore;
    use std::fs;

    fn persist_extra_tab(store: &TestProject, tab: WorkbenchTab) -> AppResult<()> {
        let mut tabs = store.layout().tabs;
        tabs.push(tab);
        store.persist_tabs(tabs, &store.chat_id)
    }

    #[test]
    fn tabs_of_foreign_roots_and_bad_paths_are_neither_saved_nor_restored() {
        let store = TestProject::new();
        fs::write(store.folders.root("root").join("main.rs"), "").unwrap();
        let foreign = store.add_project("foreign").roots[0].id.clone();
        store.switch_to(&store.id);
        let own = store.root_id.as_str();
        let main = "main.rs";
        for (case, kind, root, path, repository) in [
            ("foreign root", "file", foreign.as_str(), main, None),
            ("escaping path", "file", own, "src/../main.rs", None),
            ("file with repository", "file", own, main, Some((own, "a"))),
            (
                "file with root repository",
                "file",
                own,
                main,
                Some((own, "")),
            ),
            (
                "other repository root",
                "diff",
                own,
                main,
                Some(("no", "a")),
            ),
            ("other root repository", "diff", own, main, Some(("no", ""))),
            (
                "foreign repository",
                "diff",
                own,
                main,
                Some((&foreign, "a")),
            ),
            (
                "foreign root repository",
                "diff",
                own,
                main,
                Some((&foreign, "")),
            ),
        ] {
            let mut tab = new_tab("bad", kind, 1);
            tab.resource = Some(ResourceRef {
                root_id: root.into(),
                relative_path: path.into(),
            });
            tab.repository = repository.map(|(root, path)| RepositoryRef {
                root_id: root.into(),
                relative_path: path.into(),
            });
            let metadata = match &tab.repository {
                Some(repository) => {
                    serde_json::json!({"resource": tab.resource, "repository": repository})
                }
                None => serde_json::json!({"resource": tab.resource}),
            };
            assert!(persist_extra_tab(&store, tab).is_err(), "saved {case}");

            store.execute(
                "INSERT INTO workbench_tabs
                 (id,project_id,kind,title,position,pinned,dirty,metadata_json,created_at,updated_at)
                 VALUES ('bad',?1,?2,'bad',1,0,0,?3,1,1)",
                params![store.id, kind, metadata.to_string()],
            );
            assert!(
                store.database.bootstrap_snapshot().is_err(),
                "restored {case}"
            );
            store.execute("DELETE FROM workbench_tabs WHERE id='bad'", []);
        }
        assert_eq!(store.snapshot().tabs.len(), 1);
    }

    #[test]
    fn diff_tabs_keep_their_nested_or_root_repository() {
        for path in ["vendor/nested", ""] {
            let store = TestProject::new();
            let diff = WorkbenchTab {
                resource: Some(store.resource("main.rs")),
                repository: Some(RepositoryRef {
                    root_id: store.root_id.clone(),
                    relative_path: path.into(),
                }),
                ..new_tab("diff", "diff", 1)
            };
            persist_extra_tab(&store, diff.clone()).unwrap();
            let restored = store.snapshot();
            let restored = find_tab(&restored.tabs, "diff");
            assert_eq!(restored.repository, diff.repository);
            assert_eq!(restored.resource, diff.resource);
        }
    }

    #[test]
    fn a_corrupt_selection_falls_back_to_the_first_root() {
        let store = TestProject::new();
        store.execute(
            "UPDATE project_layouts
             SET selected_root_id='foreign',selected_relative_path='src/../main.rs'",
            [],
        );
        let restored = store.snapshot();
        assert_eq!(restored.selected_root_id.as_ref(), Some(&store.root_id));
        assert!(restored.selected_resource.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_tab_with_the_wrong_letter_case_is_not_saved() {
        let store = TestProject::new();
        fs::write(store.folders.root("root").join("main.rs"), "").unwrap();
        for (path, saved) in [("MAIN.RS", false), ("main.rs", true)] {
            let tab = WorkbenchTab {
                resource: Some(store.resource(path)),
                ..new_tab("file", "file", 1)
            };
            assert_eq!(persist_extra_tab(&store, tab).is_ok(), saved, "{path}");
        }
    }

    #[test]
    fn restore_drops_clean_tabs_of_deleted_files_and_keeps_unsaved_ones() {
        let store = TestProject::new();
        let folder = store.folders.root("root/scratch");
        let mut tabs = store.layout().tabs;
        for (position, (name, dirty)) in [("clean.ts", false), ("unsaved.ts", true)]
            .into_iter()
            .enumerate()
        {
            fs::write(folder.join(name), "const x = 1;\n").unwrap();
            tabs.push(WorkbenchTab {
                dirty,
                resource: Some(store.resource(&format!("scratch/{name}"))),
                ..new_tab(name, "file", position + 1)
            });
        }
        store.persist_tabs(tabs, "clean.ts").unwrap();
        assert_eq!(store.snapshot().tabs.len(), 3);
        fs::remove_dir_all(folder).unwrap();

        let restored = store.snapshot();
        let ids: Vec<_> = restored.tabs.iter().map(|tab| tab.id.as_str()).collect();
        assert_eq!(ids, [store.chat_id.as_str(), "unsaved.ts"]);
        assert_eq!(restored.active_tab_id.as_ref(), Some(&store.chat_id));
    }
}
