//! Contracts for durable delegation persistence, parent-delete purge (F8),
//! and keyset-paged startup reconciliation past 256 rows (F7):
//! 1. Deleting an archived parent chat while a delegated child is still active
//!    is refused fail-closed; once all descendants settle, deleting the parent
//!    purges all child chats in the same transaction with zero orphaned rows.
//! 2. `reconcile_delegation_on_startup` scans all active/queued rows beyond 256
//!    settled rows via keyset pagination, fails running rows as `appClosed`,
//!    returns approved queued rows with their persisted `initial_prompt`, and
//!    fails queued rows missing `initial_prompt`.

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
    cancel_descendants_in_store, create_delegated_subthread, get_delegated_subthread,
    insert_new_chat, reconcile_delegation_on_startup, transition_subthread_state,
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
fn purging_parent_chat_refuses_active_descendants_then_purges_settled_atomically() {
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
            initial_prompt: "Run review A",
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
            initial_prompt: "Run research B",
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

    // Archive parent chat.
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
        current_layout: live_layout(&db, &project),
    })
    .unwrap();

    // F8: deleting while c1 is still active MUST fail closed.
    let refused = db.delete_archived_chat(&ChatDeleteRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
    });
    assert!(refused.is_err(), "active descendant must block purge");
    assert!(
        get_delegated_subthread(&db, &project, &c1.child_chat_id)
            .unwrap()
            .is_some()
    );

    // Cancel active descendants first, then purge succeeds atomically.
    let cancelled = cancel_descendants_in_store(&db, &project, &parent, "parentDeleted").unwrap();
    assert_eq!(cancelled, vec![c1.child_chat_id.clone()]);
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

#[test]
fn reconcile_scans_all_active_rows_past_256_settled_rows_and_preserves_initial_prompt() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-delegation-reconcile-paged");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
    let project = db.create_project_from_root(&repo).unwrap().id;

    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    let parent = insert_new_chat(&tx, &project, false, None).unwrap();

    // Seed 270 settled rows before our in-flight rows to prove keyset paging
    // never drops active rows beyond 256.
    for i in 0..270 {
        let child = insert_new_chat(&tx, &project, false, None).unwrap();
        tx.execute(
            "INSERT INTO delegated_subthreads(
               child_chat_id, project_id, parent_chat_id, root_chat_id, depth, role,
               access_mode, workspace_mode, lifecycle, wake_mode, created_at, updated_at
             ) VALUES (?1,?2,?3,?3,1,'review','readOnly','readOnly','completed','always',?4,?4)",
            rusqlite::params![child, project, parent, 100 + i],
        )
        .unwrap();
    }

    let late_running = insert_new_chat(&tx, &project, false, None).unwrap();
    tx.execute(
        "INSERT INTO delegated_subthreads(
           child_chat_id, project_id, parent_chat_id, root_chat_id, depth, role,
           access_mode, workspace_mode, lifecycle, wake_mode, created_at, updated_at
         ) VALUES (?1,?2,?3,?3,1,'review','readOnly','readOnly','running','always',500,500)",
        rusqlite::params![late_running, project, parent],
    )
    .unwrap();

    let late_queued_ok = insert_new_chat(&tx, &project, false, None).unwrap();
    tx.execute(
        "INSERT INTO delegated_subthreads(
           child_chat_id, project_id, parent_chat_id, root_chat_id, depth, role,
           access_mode, workspace_mode, lifecycle, wake_mode, initial_prompt, created_at, updated_at
         ) VALUES (?1,?2,?3,?3,1,'review','ask','readOnly','queued','always','Persisted prompt',501,501)",
        rusqlite::params![late_queued_ok, project, parent],
    )
    .unwrap();

    let late_queued_no_prompt = insert_new_chat(&tx, &project, false, None).unwrap();
    tx.execute(
        "INSERT INTO delegated_subthreads(
           child_chat_id, project_id, parent_chat_id, root_chat_id, depth, role,
           access_mode, workspace_mode, lifecycle, wake_mode, initial_prompt, created_at, updated_at
         ) VALUES (?1,?2,?3,?3,1,'review','readOnly','readOnly','queued','always',NULL,502,502)",
        rusqlite::params![late_queued_no_prompt, project, parent],
    )
    .unwrap();
    tx.commit().unwrap();
    drop(conn);

    let report = reconcile_delegation_on_startup(&db, |_| false).unwrap();
    assert!(report.failed_app_closed.contains(&late_running));
    assert!(report.failed_app_closed.contains(&late_queued_no_prompt));
    assert!(report.redispatch_queued.iter().any(|c| {
        c.child_chat_id == late_queued_ok
            && c.initial_prompt == "Persisted prompt"
            && c.access_mode == "ask"
    }));
}

#[test]
fn rail_excludes_delegated_children_and_exposes_parent_active_child_count() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-delegation-rail-f6");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let project = db.create_project_from_root(&repo).unwrap().id;
    let layout = live_layout(&db, &project);
    let parent = db.create_chat_with_parent(&project, &layout, None).unwrap();
    let CreateSubthreadOutcome::Created(child) = create_delegated_subthread(
        &db,
        CreateSubthreadInput {
            project_id: &project,
            parent_chat_id: &parent,
            parent_turn_id: None,
            title: "Hidden child",
            initial_prompt: "Audit parser",
            role: "review",
            binding_id: Some("codex"),
            model_id: Some("gpt-6.3-astra"),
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

    let snap = db
        .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
        .unwrap();
    let proj = snap.projects.iter().find(|p| p.id == project).unwrap();
    assert!(
        proj.rail_chats.iter().all(|c| c.id != child.child_chat_id),
        "F6: delegated child must never appear in sidebar rail"
    );
    let parent_row = proj
        .rail_chats
        .iter()
        .find(|c| c.id == parent)
        .expect("parent chat in rail");
    assert_eq!(parent_row.active_subagent_count, 1);

    let _ = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &child.child_chat_id,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Completed,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: true,
            progress_at_ms: Some(200),
        },
    )
    .unwrap();
    let snap2 = db
        .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
        .unwrap();
    let parent_row2 = snap2
        .projects
        .iter()
        .find(|p| p.id == project)
        .unwrap()
        .rail_chats
        .iter()
        .find(|c| c.id == parent)
        .unwrap();
    assert_eq!(parent_row2.active_subagent_count, 0);
}
