use std::{
    fs,
    path::{Path, PathBuf},
};

use uuid::Uuid;

use super::*;
use crate::{editor, state::AppState, workbench::persistence::store::WorkbenchStore};
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_domain::{chat::ProjectLayoutRequest, project::ProjectSwitchRequest};
use sage_workbench_store::editor_persistence::store::EditorBufferStore;
use sage_workbench_store::project_registry::{ProjectRegistryStore, create::ProjectCreateStore};
use sage_workspace::Workspace;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

struct Folders {
    base: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("sage-projects-shell-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        Self { base }
    }

    fn root(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn layout(snapshot: &sage_domain::project::BootstrapSnapshot) -> ProjectLayoutRequest {
    ProjectLayoutRequest {
        project_id: snapshot.project.as_ref().unwrap().id.clone(),
        tabs: snapshot.tabs.clone(),
        active_tab_id: snapshot.active_tab_id.clone(),
        selected_root_id: snapshot.selected_root_id.clone(),
        selected_resource: snapshot.selected_resource.clone(),
    }
}

#[test]
fn process_root_authority_rejects_unknown_and_foreign_roots() {
    runtime().block_on(async {
        let folders = Folders::new();
        let database = crate::database::open_database(Path::new(":memory:")).unwrap();
        let foreign = database
            .create_project_with_chat(&folders.root("foreign"))
            .unwrap();
        let active = database
            .create_project_with_chat(&folders.root("active"))
            .unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(active.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();

        assert!(
            database
                .project_root_authority(&context, &SageRootId::parse("root-unknown").unwrap())
                .is_err()
        );
        assert!(
            database
                .project_root_authority(
                    &context,
                    &SageRootId::parse(foreign.roots[0].id.clone()).unwrap()
                )
                .is_err()
        );
    });
}

#[test]
fn process_root_authority_rejects_noncanonical_alias_and_missing_root() {
    runtime().block_on(async {
        let folders = Folders::new();
        let root = folders.root("root");
        let database = crate::database::open_database(Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let root_id = SageRootId::parse(project.roots[0].id.clone()).unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();

        database
            .connection()
            .execute(
                "UPDATE project_roots SET absolute_path=?2 WHERE id=?1",
                rusqlite::params![root_id.as_str(), root.join(".").to_string_lossy()],
            )
            .unwrap();
        assert!(database.project_root_authority(&context, &root_id).is_err());

        database
            .connection()
            .execute(
                "UPDATE project_roots SET absolute_path=?2 WHERE id=?1",
                rusqlite::params![root_id.as_str(), root.to_string_lossy()],
            )
            .unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(database.project_root_authority(&context, &root_id).is_err());
    });
}

#[test]
fn retained_process_root_detects_or_blocks_directory_substitution() {
    runtime().block_on(async {
        let folders = Folders::new();
        let root = folders.root("root");
        let moved = folders.base.join("moved");
        let database = crate::database::open_database(Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();
        let authority = database.selected_project_root_authority(&context).unwrap();

        match fs::rename(&root, &moved) {
            Ok(()) => {
                fs::create_dir_all(&root).unwrap();
                assert!(authority.revalidate().is_err());
            }
            Err(_) => {
                assert!(authority.revalidate().is_ok());
            }
        }
        drop(authority);
    });
}

#[cfg(unix)]
#[test]
fn process_root_authority_rejects_registered_symlink_alias() {
    use std::os::unix::fs::symlink;

    runtime().block_on(async {
        let folders = Folders::new();
        let root = folders.root("root");
        let alias = folders.base.join("alias");
        symlink(&root, &alias).unwrap();
        let database = crate::database::open_database(Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let root_id = SageRootId::parse(project.roots[0].id.clone()).unwrap();
        database
            .connection()
            .execute(
                "UPDATE project_roots SET absolute_path=?2 WHERE id=?1",
                rusqlite::params![root_id.as_str(), alias.to_string_lossy()],
            )
            .unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();

        assert!(database.project_root_authority(&context, &root_id).is_err());
    });
}

#[cfg(windows)]
#[test]
fn process_root_authority_rejects_registered_windows_directory_alias() {
    runtime().block_on(async {
        let folders = Folders::new();
        let root = folders.root("root");
        let alias = folders.base.join("alias");
        if std::os::windows::fs::symlink_dir(&root, &alias).is_err() {
            return;
        }
        let database = crate::database::open_database(Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let root_id = SageRootId::parse(project.roots[0].id.clone()).unwrap();
        database
            .connection()
            .execute(
                "UPDATE project_roots SET absolute_path=?2 WHERE id=?1",
                rusqlite::params![root_id.as_str(), alias.to_string_lossy()],
            )
            .unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();

        assert!(database.project_root_authority(&context, &root_id).is_err());
    });
}

#[test]
fn same_relative_path_in_two_roots_has_independent_durable_buffers() {
    let folders = Folders::new();
    let left = folders.root("left");
    let right = folders.root("right");
    fs::write(left.join("src.rs"), "left\n").unwrap();
    fs::write(right.join("src.rs"), "right\n").unwrap();
    let database = crate::database::open_database(Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&left).unwrap();
    let project = database.add_project_root(&project.id, &right).unwrap();
    let records = database.root_records(&project.id).unwrap();

    for (index, record) in records.iter().enumerate() {
        let workspace = Workspace::open(&project.id, &record.id, &record.absolute_path).unwrap();
        let resource = workspace.resource("src.rs").unwrap();
        let opened = editor::open_document(&database, &workspace, &resource).unwrap();
        editor::snapshot_buffer(
            &database,
            &workspace,
            sage_domain::editor::BufferSnapshotRequest {
                resource,
                base: opened.base,
                line_ending: opened.line_ending,
                content: format!("dirty-{index}\n"),
                revision: 1,
            },
        )
        .unwrap();
    }

    let buffers = database.dirty_editor_buffers(&project.id, None).unwrap();
    assert_eq!(buffers.len(), 2);
    assert_ne!(buffers[0].resource.root_id, buffers[1].resource.root_id);
    assert!(
        buffers
            .iter()
            .all(|buffer| buffer.resource.relative_path == "src.rs")
    );
}

#[test]
fn switching_projects_restores_layout_and_dirty_buffer_metadata() {
    let folders = Folders::new();
    let root_a = folders.root("a");
    let root_b = folders.root("b");
    fs::write(root_a.join("dirty.txt"), "base\n").unwrap();
    let database = crate::database::open_database(Path::new(":memory:")).unwrap();
    let project_a = database.create_project_with_chat(&root_a).unwrap();
    let record_a = database
        .root_records(&project_a.id)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let workspace_a =
        Workspace::open(&project_a.id, &record_a.id, &record_a.absolute_path).unwrap();
    let resource = workspace_a.resource("dirty.txt").unwrap();
    let opened = editor::open_document(&database, &workspace_a, &resource).unwrap();
    editor::snapshot_buffer(
        &database,
        &workspace_a,
        sage_domain::editor::BufferSnapshotRequest {
            resource,
            base: opened.base,
            line_ending: opened.line_ending,
            content: "recover me\n".into(),
            revision: 2,
        },
    )
    .unwrap();

    let project_b = database.create_project_with_chat(&root_b).unwrap();
    let current = database.bootstrap_snapshot().unwrap();
    database
        .switch_project(&ProjectSwitchRequest {
            target_project_id: project_a.id.clone(),
            current_layout: layout(&current),
        })
        .unwrap();
    let restored = database.bootstrap_snapshot().unwrap();
    assert_eq!(restored.project.unwrap().id, project_a.id);
    let buffers = database.dirty_editor_buffers(&project_a.id, None).unwrap();
    assert_eq!(buffers[0].content, "recover me\n");
    assert_eq!(database.project_list().unwrap().len(), 2);
    assert_ne!(project_a.id, project_b.id);
}
