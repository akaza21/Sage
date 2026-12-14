//! Black-box contract tests for Data cleanup purging `chat-search.db` alongside `sage.db`.
//!
//! Contracts locked in:
//! 1. `DataCleanupStore::clean_up(project, CleanupScope::Archived)` deletes archived chats from
//!    `sage.db` AND removes their indexed transcript entries from `chat-search.db` so deleted
//!    text is no longer searchable on disk, while keeping active chats searchable.

use std::time::Duration;

use sage_acp_store::open_migrated_database;
use sage_db::chat_search_index::IndexedChatItem;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ChatLifecycleRequest, ProjectLayoutRequest};
use sage_domain::harness::HarnessDefinition;
use sage_workbench_store::{
    ChatArchiveStore, ChatCreateStore, CleanupScope, DataCleanupStore, HarnessCatalogRestore,
    ProjectCreateStore, WorkbenchStore,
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

fn live_layout(db: &sage_db::database::Database, project_id: &str) -> ProjectLayoutRequest {
    let snap = db.bootstrap_snapshot_with_catalog(&NoCatalog).unwrap();
    ProjectLayoutRequest {
        project_id: project_id.to_owned(),
        tabs: snap.tabs,
        active_tab_id: snap.active_tab_id,
        selected_root_id: snap.selected_root_id,
        selected_resource: snap.selected_resource,
    }
}

#[test]
fn data_cleanup_purges_deleted_chats_from_chat_search_index() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-cleanup-search-purge");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .expect("open migrated db");

    let project = db.create_project_from_root(&repo).unwrap();
    let archived_chat = db
        .create_chat_with_parent(&project.id, &live_layout(&db, &project.id), None)
        .unwrap();
    let live_chat = db
        .create_chat_with_parent(&project.id, &live_layout(&db, &project.id), None)
        .unwrap();
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.id.clone(),
        chat_id: archived_chat.clone(),
        current_layout: live_layout(&db, &project.id),
    })
    .unwrap();

    db.chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "i-1".into(),
            project_id: project.id.clone(),
            chat_id: archived_chat,
            session_id: "s-1".into(),
            turn_id: "t-1".into(),
            created_at: 10,
            ordinal: 1,
            content: "secret archived nebula tokenphrase".into(),
        })
        .unwrap();
    db.chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "i-2".into(),
            project_id: project.id.clone(),
            chat_id: live_chat.clone(),
            session_id: "s-2".into(),
            turn_id: "t-2".into(),
            created_at: 20,
            ordinal: 1,
            content: "active live nebula tokenphrase".into(),
        })
        .unwrap();

    assert_eq!(
        db.chat_search_index()
            .query(&project.id, "nebula tokenphrase", 10)
            .unwrap()
            .len(),
        2
    );

    let outcome = db.clean_up(&project.id, CleanupScope::Archived).unwrap();
    assert_eq!(outcome.deleted, 1);
    assert!(outcome.refusal.is_none());

    let remaining = db
        .chat_search_index()
        .query(&project.id, "nebula tokenphrase", 10)
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].chat_id, live_chat);
}
