//! Contracts for durable delegation persistence and parent-delete purge:
//! 1. Deleting an archived parent chat purges all delegated child chats in the
//!    same transaction, leaving zero orphaned `chats` or `delegated_subthreads`.
//! 2. `active_descendant_chat_ids` returns typed `AppResult` and tracks active
//!    9-state children (`queued`, `starting`, `running`, `waiting`) only.

use std::time::Duration;

use sage_acp_store::open_migrated_database;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ChatDeleteRequest, ChatLifecycleRequest, ProjectLayoutRequest};
use sage_domain::harness::HarnessDefinition;
use sage_workbench_store::{
    ArchivedChatDeleteStore, ChatArchiveStore, ChatCreateStore, CreateSubthreadInput,
    CreateSubthreadOutcome, HarnessCatalogRestore, ProjectCreateStore, SubthreadState,
    TransitionRequest, WakeMode, WorkbenchStore, WorkspaceMode, active_descendant_chat_ids,
    create_delegated_subthread, transition_subthread_state,
};

struct EmptyCatalog;

impl HarnessCatalogRestore for EmptyCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        Vec::new()
    }
    fn restore_binding(&self, binding_id: &str, _: &mut Vec<HarnessDefinition>) -> String {
        binding_id.to_owned()
    }
    fn harness_serving_binding(&self, _: &str) -> Option<String> {
        None
    }
    fn preferred_available_harness_id(&self, _: &[HarnessDefinition]) -> Option<String> {
        None
    }
}

fn live_layout(db: &sage_db::database::Database, project_id: &str) -> ProjectLayoutRequest {
    let snap = db
        .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
        .unwrap();
    ProjectLayoutRequest {
        project_id: project_id.to_owned(),
        tabs: snap.tabs,
        active_tab_id: snap.active_tab_id,
        selected_resource: snap.selected_resource,
        selected_root_id: snap.selected_root_id,
    }
}

#[test]
fn purging_parent_chat_removes_delegated_child_chats_atomically() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-delegation-purge");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
    let project = db.create_project_from_root(&repo).unwrap().id;
    let parent = db
        .create_chat_with_parent(&project, &live_layout(&db, &project), None)
        .unwrap();
    let keep_other = db
        .create_chat_with_parent(&project, &live_layout(&db, &project), None)
        .unwrap();

    let CreateSubthreadOutcome::Created(c1) = create_delegated_subthread(
        &db,
        CreateSubthreadInput {
            project_id: &project,
            parent_chat_id: &parent,
            parent_turn_id: None,
            title: "Child A",
            role: "review",
            binding_id: Some("codex"),
            model_id: Some("gpt-6.1-sol"),
            effort: Some("high"),
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap() else {
        panic!("expected Created");
    };

    let CreateSubthreadOutcome::Created(c2) = create_delegated_subthread(
        &db,
        CreateSubthreadInput {
            project_id: &project,
            parent_chat_id: &parent,
            parent_turn_id: None,
            title: "Child B",
            role: "research",
            binding_id: Some("antigravity"),
            model_id: Some("gemini-4-neon"),
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap() else {
        panic!("expected Created");
    };

    // Mark c2 settled so active_descendant_chat_ids only returns c1.
    let tr = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &c2.child_chat_id,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Completed,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: true,
            progress_at_ms: Some(100),
        },
    )
    .unwrap();
    assert!(tr.applied);
    let active = active_descendant_chat_ids(&db, &project, &parent).unwrap();
    assert_eq!(active, vec![c1.child_chat_id.clone()]);

    // Archive and delete parent chat: both child chats must be purged too.
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
        current_layout: live_layout(&db, &project),
    })
    .unwrap();
    db.delete_archived_chat(&ChatDeleteRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
    })
    .unwrap();

    let remaining: Vec<String> = {
        let conn = db.connection();
        let mut stmt = conn
            .prepare("SELECT id FROM chats WHERE project_id=?1 ORDER BY id")
            .unwrap();
        stmt.query_map([&project], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(remaining, vec![keep_other]);

    let lineage_left: i64 = db
        .connection()
        .query_row("SELECT COUNT(*) FROM delegated_subthreads", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(lineage_left, 0);
}
