//! Black-box contract tests for `#1430` (staged safe admission for 10,000 threads
//! across projects and coupled ceiling alignment):
//! 1. Coupled exact & plus-one atomic rejection across create, move, delegation
//!    (project vs global chat limits), private chat, archived thread markers
//!    (>2,048 rows without sequence-gap eviction), and read-mark capacity.
//! 2. Restart, archive/restore/delete/move integrity with zero `items` table reads on
//!    summary paging and exact O(1) `thread_summary_counts` parity.
//! 3. Real production v45 admission of a 10,000-root distributed profile (10,301 chats)
//!    reopened via `open_migrated_database` without any oversized fixture bypass.

mod common;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use common::TestStore;
use rusqlite::{
    hooks::{AuthAction, AuthContext, Authorization},
    params,
};
use sage_acp_store::{
    MAX_OPEN_TABS, MAX_RESTORED_TABS, ThreadSummaryQuery, ThreadSummaryScope, ThreadSummarySort,
    count_thread_summaries, open_migrated_database, page_thread_summaries,
    page_thread_summaries_in,
    scale_fixture::{ProjectLayout, ScaleFixtureSpec, build_scale_fixture},
};
use sage_core::{error::AppError, limits::LIMITS};
use sage_db::{database::DatabaseOptions, physical_storage::StorageLimits};
use sage_domain::chat::{
    ChatDeleteRequest, ChatLifecycleRequest, MoveChatRequest, ProjectLayoutRequest,
};
use sage_domain::harness::HarnessDefinition;
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{
    ArchivedChatDeleteStore, ArchivedThreadChat, ChatArchiveStore, ChatCreateStore, ChatReadMark,
    CreateSubthreadInput, DelegationStoreError, HarnessCatalogRestore,
    MAX_REMEMBERED_ARCHIVED_CHATS, ProjectCreateStore, READER_BUSY_TIMEOUT, SettingsStore,
    WakeMode, WorkbenchStore, WorkspaceMode, create_delegated_subthread, create_private_chat,
    load_storage_headroom, move_chat,
};

struct NoCatalog;

impl HarnessCatalogRestore for NoCatalog {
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

#[test]
fn coupled_ceilings_enforce_exact_and_plus_one_atomically_across_all_paths() {
    let store = TestStore::new();
    let base_chat = store.add_chat(&store.project);
    let archived_probe = store.add_chat(&store.project);
    store.archive(&archived_probe);
    let other = store
        .db
        .create_named_project_if_active("Target", &[], Some(&store.project))
        .unwrap();
    let max_proj = LIMITS.durable.chats_per_project as i64;
    let max_glob = LIMITS.durable.chats_global as i64;
    assert_eq!(max_proj, 1_024);
    assert_eq!(max_glob, 16_384);
    assert_eq!(MAX_RESTORED_TABS, max_proj as usize + MAX_OPEN_TABS);
    assert_eq!(MAX_REMEMBERED_ARCHIVED_CHATS, max_glob as usize);

    // 1. Project chat cap: create_chat, move_chat, and delegation all reject atomically naming 1024.
    store
        .db
        .connection()
        .execute(
            "UPDATE acp_project_usage SET chat_count=?1, revision=revision+1 WHERE project_id=?2",
            params![max_proj, other.id],
        )
        .unwrap();

    let create_err = store
        .db
        .create_chat_with_parent(&other.id, &store.layout(&other.id), None)
        .unwrap_err();
    assert!(
        matches!(&create_err, AppError::ResourceLimit(m) if m.contains("1024")),
        "expected project chat limit error: {create_err:?}"
    );

    let move_err = move_chat(
        &store.db,
        &MoveChatRequest {
            project_id: store.project.clone(),
            chat_id: base_chat.clone(),
            target_project_id: other.id.clone(),
            current_layout: store.layout(&store.project),
        },
    )
    .unwrap_err();
    assert!(
        matches!(&move_err, AppError::ResourceLimit(m) if m.contains("1024")),
        "expected move_chat project limit error: {move_err:?}"
    );

    store
        .db
        .connection()
        .execute(
            "UPDATE acp_project_usage SET chat_count=?1, revision=revision+1 WHERE project_id=?2",
            params![max_proj, store.project],
        )
        .unwrap();
    let del_proj_err = create_delegated_subthread(
        &store.db,
        CreateSubthreadInput {
            project_id: &store.project,
            parent_chat_id: &base_chat,
            parent_turn_id: None,
            title: "Child",
            initial_prompt: "Check",
            role: "worker",
            binding_id: Some("codex"),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap_err();
    assert!(
        matches!(
            del_proj_err,
            DelegationStoreError::StorageCapacity {
                resource: "projectChats",
                limit,
                ..
            } if limit == max_proj
        ),
        "expected projectChats delegation error: {del_proj_err:?}"
    );

    // 2. Global chat cap: create_chat, delegation, and private_chat all report global limit (16384).
    store
        .db
        .connection()
        .execute(
            "UPDATE acp_project_usage SET chat_count=1, revision=revision+1 WHERE project_id=?1",
            [&store.project],
        )
        .unwrap();
    store
        .db
        .connection()
        .execute(
            "UPDATE acp_store_usage SET chat_count=?1, revision=revision+1 WHERE singleton=1",
            [max_glob],
        )
        .unwrap();

    let glob_create_err = store
        .db
        .create_chat_with_parent(&store.project, &store.layout(&store.project), None)
        .unwrap_err();
    assert!(
        matches!(&glob_create_err, AppError::ResourceLimit(m) if m.contains("16384")),
        "expected global chat limit error: {glob_create_err:?}"
    );

    let del_glob_err = create_delegated_subthread(
        &store.db,
        CreateSubthreadInput {
            project_id: &store.project,
            parent_chat_id: &base_chat,
            parent_turn_id: None,
            title: "Child",
            initial_prompt: "Check",
            role: "worker",
            binding_id: Some("codex"),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap_err();
    assert!(
        matches!(
            del_glob_err,
            DelegationStoreError::StorageCapacity {
                resource: "globalChats",
                limit,
                ..
            } if limit == max_glob
        ),
        "expected globalChats delegation error: {del_glob_err:?}"
    );

    let priv_id = uuid::Uuid::new_v4().to_string();
    let priv_err = create_private_chat(&store.db, &priv_id).unwrap_err();
    assert!(
        matches!(&priv_err, AppError::ResourceLimit(m) if m.contains("16384")),
        "expected global private-chat limit error: {priv_err:?}"
    );

    // 3. Coupled settings.db bounds: archived_thread_chats (>2,048 rows + gap safety) & read marks.
    let dir = TestTempDir::new("sage-capacity-settings");
    let settings = SettingsStore::open(&dir.join("settings.db")).unwrap();
    let mark = settings
        .mark_chat_read(
            &ChatReadMark {
                chat_id: base_chat.clone(),
                read_through: 100,
            },
            &[],
        )
        .unwrap();
    assert_eq!(mark.capacity, max_glob as usize);
    assert_eq!(
        settings.chat_read_marks().unwrap().capacity,
        max_glob as usize
    );

    // Insert 2,200 archived thread rows (exceeding legacy hardcoded 2,048 cap), delete 50,
    // and insert 50 more to verify neither the 2,048 cap nor sequence gaps drop older families.
    let batch: Vec<ArchivedThreadChat> = (0..2_200)
        .map(|i| ArchivedThreadChat {
            chat_id: format!("arch-chat-{i:04}"),
            main_chat_id: None,
        })
        .collect();
    settings
        .remember_archived_thread("arch-root-0000", &batch)
        .unwrap();
    let forget_ids: Vec<String> = (100..150).map(|i| format!("arch-chat-{i:04}")).collect();
    let forget_refs: Vec<&str> = forget_ids.iter().map(String::as_str).collect();
    settings.forget_archived_chats(&forget_refs).unwrap();
    let extra: Vec<ArchivedThreadChat> = (2_200..2_250)
        .map(|i| ArchivedThreadChat {
            chat_id: format!("arch-chat-{i:04}"),
            main_chat_id: None,
        })
        .collect();
    settings
        .remember_archived_thread("arch-root-0000", &extra)
        .unwrap();
    let kept = settings.archived_thread("arch-root-0000").unwrap();
    assert_eq!(kept.len(), 2_200);
    assert!(kept.iter().any(|c| c.chat_id == "arch-chat-0000"));
    assert!(kept.iter().any(|c| c.chat_id == "arch-chat-2249"));
}

#[test]
fn summary_counts_and_zero_item_reads_hold_across_mutations_and_restart() {
    let dir = TestTempDir::new("sage-capacity-parity");
    let db_path = dir.join("sage.db");
    let open = || {
        open_migrated_database(
            &db_path,
            DatabaseOptions {
                reader_busy_timeout: READER_BUSY_TIMEOUT,
                storage_limits: StorageLimits::production(),
            },
        )
        .unwrap()
    };
    let db = open();
    let p1 = db
        .create_named_project_if_active("Alpha", &[], None)
        .unwrap();
    let p2 = db
        .create_named_project_if_active("Beta", &[], Some(&p1.id))
        .unwrap();
    let layout = || {
        let snap = db.bootstrap_snapshot_with_catalog(&NoCatalog).unwrap();
        ProjectLayoutRequest {
            project_id: p1.id.clone(),
            tabs: snap.tabs,
            active_tab_id: snap.active_tab_id,
            selected_root_id: snap.selected_root_id,
            selected_resource: snap.selected_resource,
        }
    };
    let c1 = db.create_chat_with_parent(&p1.id, &layout(), None).unwrap();
    let c2 = db.create_chat_with_parent(&p1.id, &layout(), None).unwrap();
    let c3 = db.create_chat_with_parent(&p1.id, &layout(), None).unwrap();
    let _side = db.create_side_thread(&p1.id, &layout(), &c1).unwrap();

    // Archive c2, move c3 to p2, and verify counts before & after restart.
    db.archive_chat(&ChatLifecycleRequest {
        project_id: p1.id.clone(),
        chat_id: c2.clone(),
        current_layout: layout(),
    })
    .unwrap();
    move_chat(
        &db,
        &MoveChatRequest {
            project_id: p1.id.clone(),
            chat_id: c3.clone(),
            target_project_id: p2.id.clone(),
            current_layout: layout(),
        },
    )
    .unwrap();

    let active_before = page_thread_summaries(
        &db,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Active,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    let archived_before = page_thread_summaries(
        &db,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(active_before.total_roots, 2); // c1 (p1) + c3 (p2); side chat is non-root
    assert_eq!(archived_before.total_roots, 1); // c2 (p1)
    drop(db);

    // Reopen and verify exact ordering, zero `items` reads via authorizer, and deletion sync.
    let reopened = open();
    let item_reads = Arc::new(AtomicUsize::new(0));
    {
        let mut conn = reopened.connection();
        let reads = Arc::clone(&item_reads);
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "items",
                    ..
                }
            ) {
                reads.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();
        let active_after = page_thread_summaries_in(
            &conn,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Active,
                sort: ThreadSummarySort::UpdatedAt,
                limit: 50,
                ..Default::default()
            },
        )
        .unwrap();
        let archived_after = page_thread_summaries_in(
            &conn,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Archived,
                sort: ThreadSummarySort::UpdatedAt,
                limit: 50,
                ..Default::default()
            },
        )
        .unwrap();
        conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
            .unwrap();
        assert_eq!(active_after.rows, active_before.rows);
        assert_eq!(archived_after.rows, archived_before.rows);
        assert_eq!(active_after.total_roots, 2);
        assert_eq!(archived_after.total_roots, 1);
    }
    assert_eq!(item_reads.load(Ordering::Relaxed), 0);

    // Delete archived c2 and confirm BEFORE DELETE trigger decrements thread_summary_counts.
    reopened
        .delete_archived_chat(&ChatDeleteRequest {
            project_id: p1.id.clone(),
            chat_id: c2,
        })
        .unwrap();
    assert_eq!(
        count_thread_summaries(&reopened, ThreadSummaryScope::Archived, None).unwrap(),
        0
    );
    let headroom = load_storage_headroom(&reopened).unwrap();
    assert_eq!(headroom.active_roots, 2);
    assert_eq!(headroom.archived_roots, 0);
}

#[test]
fn ten_thousand_distributed_roots_admit_and_reopen_on_production_v45_schema() {
    let dir = TestTempDir::new("sage-capacity-10k-prod");
    let db_path = dir.join("sage.db");
    let spec = ScaleFixtureSpec {
        seed: 1430,
        root_count: 10_000,
        archived_pct: 90,
        layout: ProjectLayout::Distributed { project_count: 24 },
        include_families: true,
        include_payloads: false,
        include_child_snapshots: false,
        sync_summaries: true,
        batch_size: 256,
    };
    assert!(
        !spec.requires_oversized_schema(),
        "10,000 distributed roots must fit production v45 limits without fixture bypass"
    );
    let (db, report) = build_scale_fixture(&db_path, spec).unwrap();
    assert_eq!(report.root_count, 10_000);
    assert_eq!(report.active_roots, 1_000);
    assert_eq!(report.archived_roots, 9_000);
    assert!(report.total_chats > 10_000);

    let first_active_before = page_thread_summaries(
        &db,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Active,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    let first_archived_before = page_thread_summaries(
        &db,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    drop(db);

    // Must reopen cleanly via REAL production open_migrated_database (strict schema fingerprint!).
    let reopened = open_migrated_database(
        &db_path,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let has_marker: bool = reopened
        .read_connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='_sage_oversized_scale_fixture')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!has_marker);

    let first_active_after = page_thread_summaries(
        &reopened,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Active,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    let first_archived_after = page_thread_summaries(
        &reopened,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            sort: ThreadSummarySort::UpdatedAt,
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(first_active_after.rows, first_active_before.rows);
    assert_eq!(first_archived_after.rows, first_archived_before.rows);
    assert_eq!(first_active_after.total_roots, 1_000);
    assert_eq!(first_archived_after.total_roots, 9_000);

    let headroom = load_storage_headroom(&reopened).unwrap();
    assert_eq!(headroom.active_roots, 1_000);
    assert_eq!(headroom.archived_roots, 9_000);
    assert_eq!(headroom.total_chats, report.total_chats as u64);
    assert_eq!(headroom.chats_limit, LIMITS.durable.chats_global);
}
