use std::collections::{HashMap, HashSet};

use rusqlite::params;
use sage_db::query::Query;
use serde_json::{Map, Value};

pub(crate) mod tab_projection;
mod tab_repository;
use sage_core::error::{AppError, AppResult, refuse};

use super::diff_ref::{refuse_snapshot_text, validate_diff_ref};
use crate::project_registry::root_record;
use sage_domain::{chat::WorkbenchTab, resource::ResourceRef};
use sage_project::RootRecord;
use sage_workspace::{Workspace, validate_contract_path};

pub(crate) use tab_projection::{
    admitted_browser_url, admitted_owner_chat, validate_tab_projection,
};
pub(crate) use tab_repository::{
    validate_layout_tab_repository, validate_root_membership, validate_tab_repository,
};

use sage_acp_store::MAX_RESTORED_TABS;
pub const MAX_RESOURCE_TABS: usize = 32;
pub const MAX_RESTORED_TAB_BYTES: i64 = 2 * 1024 * 1024;
const MAX_LAYOUT_SELECTION_BYTES: i64 = 64 * 1024;
pub(crate) const ALLOWED_TAB_KINDS: &[&str] = &[
    "chat", "file", "diff", "terminal", "search", "problems", "output", "settings", "browser",
];

type LayoutSelection = (Option<String>, Option<String>, Option<String>);

pub(crate) struct RestoredLayout {
    pub tabs: Vec<WorkbenchTab>,
    pub active_tab_id: Option<String>,
    pub selected_root_id: Option<String>,
    pub selected_resource: Option<ResourceRef>,
}

type WorkspaceCache<'a> = HashMap<&'a str, Option<Workspace>>;

pub(crate) fn restore_layout(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &[RootRecord],
) -> AppResult<RestoredLayout> {
    let root_map = roots
        .iter()
        .map(|root| (root.id.as_str(), root))
        .collect::<HashMap<_, _>>();
    let mut workspaces: WorkspaceCache<'_> = HashMap::with_capacity(roots.len());
    let tabs = load_tabs(connection, project_id, &root_map, &mut workspaces)?;
    let selection = connection.maybe(
        "SELECT active_tab_id, selected_root_id, selected_relative_path,
                COALESCE(length(CAST(active_tab_id AS BLOB)), 0)
                  + COALESCE(length(CAST(selected_root_id AS BLOB)), 0)
                  + COALESCE(length(CAST(selected_relative_path AS BLOB)), 0)
         FROM project_layouts WHERE project_id = ?1",
        [project_id],
        |row| {
            let fits = row.get::<_, i64>(3)? <= MAX_LAYOUT_SELECTION_BYTES;
            fits.then(|| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .transpose()
        },
    )?;
    let (configured_tab, configured_root, selected_relative_path): LayoutSelection = selection
        .unwrap_or_else(|| Some(LayoutSelection::default()))
        .ok_or_else(|| {
            AppError::ResourceLimit("persisted layout selection exceeds its byte limit".into())
        })?;
    let active_tab_id = configured_tab
        .filter(|id| tabs.iter().any(|tab| &tab.id == id))
        .or_else(|| tabs.first().map(|tab| tab.id.clone()));
    let configured_root = configured_root.and_then(|id| root_map.get(id.as_str()).copied());
    let selected_resource =
        configured_root
            .zip(selected_relative_path)
            .and_then(|(root, relative_path)| {
                validate_path_cached(root, &relative_path, &mut workspaces).ok()?;
                Some(ResourceRef {
                    root_id: root.id.clone(),
                    relative_path,
                })
            });
    Ok(RestoredLayout {
        tabs,
        active_tab_id,
        selected_root_id: configured_root
            .or(roots.first())
            .map(|root| root.id.clone()),
        selected_resource,
    })
}

pub(crate) fn validate_resource_for_project(
    connection: &rusqlite::Connection,
    project_id: &str,
    root_id: &str,
    relative_path: &str,
) -> AppResult<()> {
    let root = connection
        .maybe(
            "SELECT id, project_id, absolute_path, ordinal
             FROM project_roots WHERE id = ?1 AND project_id = ?2",
            [root_id, project_id],
            root_record,
        )?
        .ok_or_else(|| {
            AppError::InvalidRequest("layout resource root does not belong to its project".into())
        })?;
    let mut workspaces: WorkspaceCache<'_> = HashMap::with_capacity(1);
    validate_path_cached(&root, relative_path, &mut workspaces)
}

fn load_tabs<'a>(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &HashMap<&'a str, &'a RootRecord>,
    workspaces: &mut WorkspaceCache<'a>,
) -> AppResult<Vec<WorkbenchTab>> {
    let row_limit = MAX_RESTORED_TABS as i64 + 1;
    let (count, bytes): (i64, i64) = connection.one(
        "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM (
           SELECT length(CAST(id AS BLOB)) + length(CAST(kind AS BLOB))
             + length(CAST(title AS BLOB)) + length(CAST(metadata_json AS BLOB))
             + COALESCE(length(CAST(status AS BLOB)), 0) AS bytes
           FROM workbench_tabs WHERE project_id = ?1 LIMIT ?2
         )",
        params![project_id, row_limit],
        |row| row.try_into(),
    )?;
    if count == row_limit {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_RESTORED_TABS}-tab restore limit"
        )));
    }
    if bytes > MAX_RESTORED_TAB_BYTES {
        return Err(AppError::ResourceLimit(
            "persisted tabs exceed restore count or byte limits".into(),
        ));
    }
    let raw_tabs = connection.rows(
        &format!(
            "SELECT w.id, w.kind, w.title, w.position, w.pinned, w.dirty, w.status,
                CASE
                  WHEN w.kind = 'chat' THEN COALESCE(c.updated_at, w.updated_at)
                  ELSE w.updated_at
                END,
                CASE WHEN w.kind = 'chat' THEN {} END,
                w.metadata_json
         FROM workbench_tabs w
         LEFT JOIN chat_tabs ct ON ct.project_id = w.project_id AND ct.tab_id = w.id
         LEFT JOIN chats c ON c.project_id = ct.project_id AND c.id = ct.chat_id
         WHERE w.project_id = ?1
         ORDER BY w.position LIMIT ?2",
            crate::chat_queries::CHAT_FINISHED_AT
        ),
        params![project_id, row_limit],
        |row| {
            let tab = WorkbenchTab {
                id: row.get(0)?,
                kind: row.get(1)?,
                title: row.get(2)?,
                position: row.get(3)?,
                pinned: row.get(4)?,
                dirty: row.get(5)?,
                status: row.get(6)?,
                updated_at: admit_tab_updated_at(row.get(7)?),
                finished_at: admit_tab_updated_at(row.get(8)?),
                ..WorkbenchTab::default()
            };
            Ok((tab, row.get::<_, String>(9)?))
        },
    )?;
    let mut tabs = Vec::with_capacity(raw_tabs.len());
    for (tab, metadata) in raw_tabs {
        tabs.push(restore_tab(project_id, roots, workspaces, tab, &metadata)?);
    }
    validate_tab_projection(&tabs)?;
    prune_missing_clean_file_tabs(connection, project_id, roots, workspaces, tabs)
}

fn restore_tab<'a>(
    project_id: &str,
    roots: &HashMap<&'a str, &'a RootRecord>,
    workspaces: &mut WorkspaceCache<'a>,
    mut tab: WorkbenchTab,
    metadata: &str,
) -> AppResult<WorkbenchTab> {
    if !ALLOWED_TAB_KINDS.contains(&tab.kind.as_str()) {
        return refuse(format!("persisted tab has unsupported kind {}", tab.kind));
    }
    let metadata: Map<String, Value> = parsed(serde_json::from_str(metadata))?;
    refuse_snapshot_text(&metadata)?;
    let field = |name| metadata.get(name).cloned();
    tab.resource = parsed(field("resource").map(serde_json::from_value).transpose())?;
    tab.repository = parsed(field("repository").map(serde_json::from_value).transpose())?;
    tab.diff_ref = parsed(field("diffRef").map(serde_json::from_value).transpose())?;
    validate_diff_ref(project_id, &tab)?;
    validate_tab_repository(&tab.kind, tab.resource.as_ref(), tab.repository.as_ref())?;
    if tab.resource.is_some() != matches!(tab.kind.as_str(), "file" | "diff") {
        return refuse("persisted File and Diff tabs, and no others, carry a resource");
    }
    let root = |id: &str| {
        roots.get(id).copied().ok_or_else(|| {
            AppError::InvalidRequest("persisted tab root is foreign to its project".into())
        })
    };
    if let Some(repository) = &tab.repository {
        let root = root(&repository.root_id)?;
        if !repository.relative_path.is_empty() {
            validate_path_cached(root, &repository.relative_path, workspaces)?;
        }
    }
    if let Some(resource) = &tab.resource {
        validate_path_cached(
            root(&resource.root_id)?,
            &resource.relative_path,
            workspaces,
        )?;
    }
    if tab.kind == "browser" {
        let text = |name| metadata.get(name).and_then(Value::as_str);
        tab.browser_url = text("browserUrl")
            .and_then(admitted_browser_url)
            .map(str::to_owned);
        tab.owner_chat_id = text("ownerChatId")
            .and_then(admitted_owner_chat)
            .map(str::to_owned);
        tab.status = Some("closed".into());
    }
    Ok(tab)
}

fn parsed<T>(value: serde_json::Result<T>) -> AppResult<T> {
    value.map_err(|error| AppError::InvalidRequest(error.to_string()))
}

fn prune_missing_clean_file_tabs<'a>(
    connection: &rusqlite::Connection,
    project_id: &str,
    roots: &HashMap<&'a str, &'a RootRecord>,
    workspaces: &mut WorkspaceCache<'a>,
    tabs: Vec<WorkbenchTab>,
) -> AppResult<Vec<WorkbenchTab>> {
    if !tabs.iter().any(|tab| tab.kind == "file" && !tab.dirty) {
        return Ok(tabs);
    }
    let buffered = connection
        .rows(
            "SELECT root_id, relative_path FROM editor_buffers WHERE project_id = ?1",
            [project_id],
            |row| <(String, String)>::try_from(row),
        )
        .map(HashSet::<_>::from_iter)?;
    let mut retained = Vec::with_capacity(tabs.len());
    for tab in tabs {
        if tab.kind == "file"
            && !tab.dirty
            && let Some(resource) = tab.resource.as_ref()
            && !buffered.contains(&(resource.root_id.clone(), resource.relative_path.clone()))
            && let Some(root) = roots.get(resource.root_id.as_str()).copied()
            && let Some(workspace) = cached_workspace(root, workspaces)
            && matches!(
                workspace.root().join(&resource.relative_path).try_exists(),
                Ok(false)
            )
        {
            continue;
        }
        retained.push(tab);
    }
    Ok(retained)
}

fn admit_tab_updated_at(value: Option<i64>) -> Option<i64> {
    value.filter(|stamp| *stamp > 0)
}

fn cached_workspace<'a, 'b>(
    root: &'a RootRecord,
    workspaces: &'b mut WorkspaceCache<'a>,
) -> Option<&'b Workspace> {
    workspaces
        .entry(root.id.as_str())
        .or_insert_with(|| {
            Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path).ok()
        })
        .as_ref()
}

fn validate_path_cached<'a>(
    root: &'a RootRecord,
    relative_path: &str,
    workspaces: &mut WorkspaceCache<'a>,
) -> AppResult<()> {
    validate_contract_path(relative_path, false)?;
    let Some(workspace) = cached_workspace(root, workspaces) else {
        return Ok(());
    };
    if workspace.root().join(relative_path).try_exists()? {
        let resource = ResourceRef {
            root_id: root.id.clone(),
            relative_path: relative_path.into(),
        };
        workspace.validate_resource(&resource, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestProject, find_tab, new_tab};
    use crate::workbench::persistence::store::WorkbenchStore;
    use sage_domain::repository::RepositoryRef;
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
