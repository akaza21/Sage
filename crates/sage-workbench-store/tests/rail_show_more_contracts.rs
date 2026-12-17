//! W57-P2-7 contracts for the project rail "Show more" path:
//! 1. One query path serves every limit: pinned and position-ordered chats that fall
//!    outside the recency window survive an expanded per-project limit.
//! 2. At `MAX_EXPANDED_RAIL_CHATS` the rail no longer reports more chats to load, so
//!    the "Show more" row hides even when the project holds more chats.

use std::time::Duration;

use sage_acp_store::open_migrated_database;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_workbench_store::{
    MAX_EXPANDED_RAIL_CHATS, ProjectCreateStore, ProjectRegistryStore, RailChatLimits,
};

#[test]
fn show_more_keeps_position_ordered_chats_and_hides_at_cap() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-rail-show-more");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
    let project = db.create_project_from_root(&repo).unwrap().id;
    {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        // Recency and position agree for t0..t209 (newest = first); `old-first` sits
        // first by position but last by recency; t150 is pinned.
        let insert = "INSERT INTO workbench_tabs(id,project_id,kind,title,position,pinned,
            metadata_json,created_at,updated_at) VALUES(?1,?2,'chat',?1,?3,?4,'{}',1,?5)";
        for i in 0..210_i64 {
            let id = format!("t{i}");
            let row = rusqlite::params![id, project, 1_000 + i, i == 150, 1_000_000 - i];
            tx.execute(insert, row).unwrap();
        }
        tx.execute(
            insert,
            rusqlite::params!["old-first", project, 500, false, 0],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let rail = |limit: usize| {
        let limits = RailChatLimits::from([(project.clone(), limit)]);
        db.project_list(&limits)
            .unwrap()
            .into_iter()
            .find(|item| item.id == project)
            .unwrap()
    };

    let expanded = rail(40);
    let ids: Vec<&str> = expanded.rail_chats.iter().map(|c| c.id.as_str()).collect();
    assert!(
        ids.contains(&"old-first") && ids.contains(&"t150"),
        "{ids:?}"
    );
    assert!(expanded.rail_chats.len() > 40 && expanded.rail_chats_truncated);

    let capped = rail(MAX_EXPANDED_RAIL_CHATS + 50);
    assert!(capped.rail_chats.iter().any(|c| c.id == "old-first"));
    assert!(
        capped.rail_chats.len() < 212,
        "project still holds more chats"
    );
    assert!(!capped.rail_chats_truncated, "Show more hides at the cap");
}
