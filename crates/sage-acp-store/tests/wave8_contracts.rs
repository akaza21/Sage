//! Black-box contract tests for Wave 8 store fixes:
//! 1. S-18: `apply_harness_title_in` sets a title once from `default`/`prompt` and never
//!    overwrites an already-generated `harness` title or `user`-renamed title on Turn 2+.

use std::path::Path;

use sage_acp_core::ChatTitleSource;
use sage_acp_store::{
    apply_harness_title_in, insert_chat_records, insert_project_row, open_migrated_database,
    seed_empty_project,
};

#[test]
fn harness_title_is_written_once_and_never_overwritten_on_later_turns() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");
    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    insert_project_row(&tx, "p1", "Sage", 1).unwrap();
    seed_empty_project(&tx, "p1", None, 1).unwrap();
    insert_chat_records(&tx, "p1", "c1", "Chat: New chat", "{}", 1).unwrap();
    insert_chat_records(&tx, "p1", "c2", "Chat: User Renamed", "{}", 1).unwrap();
    tx.execute(
        "UPDATE chats SET title_source = 'user' WHERE project_id = 'p1' AND id = 'c2'",
        [],
    )
    .unwrap();
    apply_harness_title_in(
        &tx,
        "p1",
        "c1",
        "Sage App Codebase Architecture Analysis",
        10,
    )
    .unwrap();
    apply_harness_title_in(
        &tx,
        "p1",
        "c1",
        "Layer-By-Layer Explanation With Mermaid",
        20,
    )
    .unwrap();
    apply_harness_title_in(&tx, "p1", "c2", "Should Never Overwrite User Title", 20).unwrap();
    tx.commit().unwrap();

    let (c1_title, c1_source): (String, String) = conn
        .query_row(
            "SELECT title, title_source FROM chats WHERE project_id='p1' AND id='c1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(c1_title, "Chat: Sage App Codebase Architecture Analysis");
    assert_eq!(c1_source, ChatTitleSource::Harness.as_str());

    let (c2_title, c2_source): (String, String) = conn
        .query_row(
            "SELECT title, title_source FROM chats WHERE project_id='p1' AND id='c2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(c2_title, "Chat: User Renamed");
    assert_eq!(c2_source, ChatTitleSource::User.as_str());
}
