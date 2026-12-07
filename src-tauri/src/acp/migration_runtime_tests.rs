use rusqlite::Connection;
#[cfg(windows)]
use rusqlite::params;
use sage_db::database::Database;

use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_store::migration::{
    schema_upgrade::item_kind::apply_through_v18, test_schema::create_v4,
};
#[cfg(windows)]
use sage_workbench_store::project_registry::ProjectRegistryStore;
use sage_workbench_store::session_events::SessionEventStore;

struct TestDir(sage_test_support::temp_dir::TestTempDir);

impl TestDir {
    fn new() -> Self {
        Self(sage_test_support::temp_dir::TestTempDir::new(
            "sage-portable-migration",
        ))
    }

    fn database(&self) -> std::path::PathBuf {
        self.0.join("sage.db")
    }
}

#[cfg(windows)]
#[test]
fn migrated_simulator_chat_lazily_creates_compatible_head_on_first_post_restart_prompt() {
    let directory = TestDir::new();
    create_v4(&directory.database(), true);

    let database = crate::database::open_database(&directory.database()).unwrap();
    let initial = database.bootstrap_snapshot().unwrap();
    assert_eq!(initial.active_tab_id.as_deref(), Some("chat-a"));
    assert_eq!(initial.session_id, None);
    assert_eq!(initial.messages.len(), 1);
    assert_eq!(initial.messages[0].id, "event-1");
    drop(database);

    let reopened = crate::database::open_database(&directory.database()).unwrap();
    let appended = reopened
        .append_simulator_turn("chat-a", "continue", "ack")
        .unwrap();
    assert_ne!(appended.session_id, "session-a");
    assert_eq!(
        appended
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .next(),
        Some("event-1")
    );
    assert_eq!(appended.messages.len(), 3);
    let first_new_session = appended.session_id.clone();
    let legacy_shape: (String, String, i64, i64) = reopened
        .connection()
        .query_row(
            "SELECT state,residency,legacy,ordinal FROM agent_sessions WHERE id='session-a'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(legacy_shape, ("closed".into(), "cold".into(), 1, 0));
    let current_shape: (String, String, i64, i64) = reopened
        .connection()
        .query_row(
            "SELECT state,residency,legacy,ordinal FROM agent_sessions WHERE id=?1",
            [&first_new_session],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(current_shape, ("ready".into(), "cold".into(), 0, 1));

    let second = reopened
        .append_simulator_turn("chat-a", "continue again", "ack")
        .unwrap();
    assert_eq!(second.session_id, first_new_session);
    let session_count: i64 = reopened
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(session_count, 2);
    drop(reopened);

    let restarted = crate::database::open_database(&directory.database()).unwrap();
    let restored = restarted.bootstrap_snapshot().unwrap();
    assert_eq!(
        restored.session_id.as_deref(),
        Some(first_new_session.as_str())
    );
    assert_eq!(restored.messages.len(), 5);
    assert_eq!(restored.messages[0].id, "event-1");
}

#[cfg(windows)]
#[test]
fn lazy_simulator_attempt_and_first_turn_roll_back_together() {
    let directory = TestDir::new();
    create_v4(&directory.database(), true);
    let database = crate::database::open_database(&directory.database()).unwrap();
    database.bootstrap_snapshot().unwrap();
    let before = simulator_durable_state(&database, "project-a", "chat-a");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        database.append_simulator_turn_with_hook("chat-a", "continue", "ack", || {
            panic!("injected interruption")
        })
    }));
    assert!(result.is_err());
    assert_eq!(
        simulator_durable_state(&database, "project-a", "chat-a"),
        before
    );
    drop(database);

    let reopened = crate::database::open_database(&directory.database()).unwrap();
    assert_eq!(
        simulator_durable_state(&reopened, "project-a", "chat-a"),
        before
    );
    let restored = reopened.bootstrap_snapshot().unwrap();
    assert_eq!(restored.session_id, None);
    assert_eq!(restored.messages.len(), 1);
    assert_eq!(restored.messages[0].id, "event-1");
}

#[cfg(windows)]
#[test]
fn migrated_empty_chat_creates_its_first_simulator_attempt_without_a_session_anchor() {
    let directory = TestDir::new();
    create_v4(&directory.database(), false);
    let database = crate::database::open_database(&directory.database()).unwrap();
    let initial = database.bootstrap_snapshot().unwrap();
    assert_eq!(initial.active_tab_id.as_deref(), Some("chat-a"));
    assert_eq!(initial.session_id, None);
    assert!(initial.messages.is_empty());
    drop(database);

    let reopened = crate::database::open_database(&directory.database()).unwrap();
    let appended = reopened
        .append_simulator_turn("chat-a", "first prompt", "ack")
        .unwrap();
    assert_eq!(appended.messages.len(), 2);
    assert!(
        appended
            .messages
            .iter()
            .all(|message| message.session_id == appended.session_id)
    );
    let session_shape: (i64, String, String, i64) = reopened
        .connection()
        .query_row(
            "SELECT ordinal,state,residency,legacy FROM agent_sessions WHERE id=?1",
            [&appended.session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(session_shape, (0, "ready".into(), "cold".into(), 0));
    drop(reopened);

    let reopened = crate::database::open_database(&directory.database()).unwrap();
    let restored = reopened.bootstrap_snapshot().unwrap();
    assert_eq!(restored.session_id, Some(appended.session_id));
    assert_eq!(restored.messages.len(), 2);
}

#[cfg(windows)]
fn simulator_durable_state(database: &Database, project_id: &str, chat_id: &str) -> Vec<i64> {
    database
        .connection()
        .query_row(
            "SELECT
               (SELECT COUNT(*) FROM agent_sessions WHERE chat_id=?2),
               (SELECT COUNT(*) FROM chat_session_heads WHERE chat_id=?2),
               (SELECT COUNT(*) FROM turns WHERE chat_id=?2),
               (SELECT COUNT(*) FROM items WHERE chat_id=?2),
               (SELECT COUNT(*) FROM session_facts WHERE chat_id=?2),
               (SELECT COUNT(*) FROM session_runtime_epochs WHERE chat_id=?2),
               (SELECT projection_revision FROM chats WHERE id=?2),
               (SELECT updated_at FROM chats WHERE id=?2),
               (SELECT session_count FROM acp_project_usage WHERE project_id=?1),
               (SELECT turn_count FROM acp_project_usage WHERE project_id=?1),
               (SELECT item_count FROM acp_project_usage WHERE project_id=?1),
               (SELECT fact_count FROM acp_project_usage WHERE project_id=?1),
               (SELECT payload_bytes FROM acp_project_usage WHERE project_id=?1),
               (SELECT revision FROM acp_project_usage WHERE project_id=?1),
               (SELECT session_count FROM acp_store_usage WHERE singleton=1),
               (SELECT turn_count FROM acp_store_usage WHERE singleton=1),
               (SELECT item_count FROM acp_store_usage WHERE singleton=1),
               (SELECT fact_count FROM acp_store_usage WHERE singleton=1),
               (SELECT item_bytes FROM acp_store_usage WHERE singleton=1),
               (SELECT fact_bytes FROM acp_store_usage WHERE singleton=1),
               (SELECT shared_payload_bytes FROM acp_store_usage WHERE singleton=1),
               (SELECT revision FROM acp_store_usage WHERE singleton=1),
               (SELECT COUNT(*) FROM acp_session_usage WHERE chat_id=?2),
               COALESCE((SELECT SUM(turn_count) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(item_count) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(item_bytes) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(fact_count) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(fact_bytes) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(payload_bytes) FROM acp_session_usage WHERE chat_id=?2),0),
               COALESCE((SELECT SUM(revision) FROM acp_session_usage WHERE chat_id=?2),0)",
            params![project_id, chat_id],
            |row| (0..30).map(|index| row.get(index)).collect(),
        )
        .unwrap()
}

#[cfg(windows)]
#[test]
fn legacy_root_keys_migrate_with_both_verbatim_and_ordinary_absolute_paths() {
    for ordinary in [false, true] {
        let directory = TestDir::new();
        create_v4(&directory.database(), false);
        let canonical = directory.0.join("root").canonicalize().unwrap();
        let expected = sage_core::win32_path::simplified(&canonical);
        let stored = if ordinary { &expected } else { &canonical };
        let connection = Connection::open(directory.database()).unwrap();
        connection
            .execute(
                "UPDATE project_roots SET absolute_path=?1,canonical_key=?2 WHERE id='root-a'",
                params![
                    stored.to_str().unwrap(),
                    canonical.to_string_lossy().to_lowercase()
                ],
            )
            .unwrap();
        drop(connection);
        let database = crate::database::open_database(&directory.database()).unwrap();
        assert_eq!(
            database.root_record("root-a").unwrap().absolute_path,
            expected
        );
    }
}

#[test]
fn portable_v4_transform_then_database_runtime_preserves_simulator_restart_and_rollback() {
    let directory = TestDir::new();
    create_v4(&directory.database(), true);
    let mut upgrade = Connection::open(directory.database()).unwrap();
    apply_through_v18(&mut upgrade).unwrap();
    upgrade.close().unwrap();

    let database = crate::database::open_database(&directory.database()).unwrap();
    let initial = database.bootstrap_snapshot().unwrap();
    assert_eq!(initial.session_id, None);
    assert_eq!(initial.messages.len(), 1);
    assert_eq!(initial.messages[0].id, "event-1");
    let before = simulator_state(&database);
    let rollback = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        database.append_simulator_turn_with_hook("chat-a", "continue", "ack", || panic!("injected"))
    }));
    assert!(rollback.is_err());
    assert_eq!(simulator_state(&database), before);
    drop(database);
    let database = crate::database::open_database(&directory.database()).unwrap();
    assert_eq!(simulator_state(&database), before);
    let after_rollback = database.bootstrap_snapshot().unwrap();
    assert_eq!(after_rollback.session_id, None);
    assert_eq!(after_rollback.messages[0].id, "event-1");
    let first = database
        .append_simulator_turn("chat-a", "continue", "ack")
        .unwrap();
    let session = first.session_id.clone();
    assert_ne!(session, "session-a");
    assert_eq!(first.messages[0].id, "event-1");
    assert_eq!(
        database
            .connection()
            .query_row(
                "SELECT state,residency,legacy,ordinal FROM agent_sessions WHERE id='session-a'",
                [],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?
                )),
            )
            .unwrap(),
        ("closed".into(), "cold".into(), 1, 0)
    );
    assert_eq!(
        database
            .connection()
            .query_row(
                "SELECT state,residency,legacy,ordinal FROM agent_sessions WHERE id=?1",
                [&session],
                |row| Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?
                )),
            )
            .unwrap(),
        ("ready".into(), "cold".into(), 0, 1)
    );
    let second = database
        .append_simulator_turn("chat-a", "again", "ack")
        .unwrap();
    assert_eq!(second.session_id, session);
    drop(database);

    let restarted = crate::database::open_database(&directory.database()).unwrap();
    let snapshot = restarted.bootstrap_snapshot().unwrap();
    assert_eq!(snapshot.session_id.as_deref(), Some(session.as_str()));
    assert_eq!(snapshot.messages.len(), 5);
    assert_eq!(snapshot.messages[0].id, "event-1");
}

#[test]
fn portable_v4_transform_then_database_runtime_creates_first_empty_chat_prompt() {
    let directory = TestDir::new();
    create_v4(&directory.database(), false);
    let mut upgrade = Connection::open(directory.database()).unwrap();
    apply_through_v18(&mut upgrade).unwrap();
    upgrade.close().unwrap();

    let database = crate::database::open_database(&directory.database()).unwrap();
    let initial = database.bootstrap_snapshot().unwrap();
    assert_eq!(initial.session_id, None);
    assert!(initial.messages.is_empty());
    let turn = database
        .append_simulator_turn("chat-a", "first prompt", "ack")
        .unwrap();
    assert_eq!(turn.messages.len(), 2);
    assert!(
        turn.messages
            .iter()
            .all(|message| message.session_id == turn.session_id)
    );
    assert_eq!(
        database
            .connection()
            .query_row(
                "SELECT ordinal,state,residency,legacy FROM agent_sessions WHERE id=?1",
                [&turn.session_id],
                |row| Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?
                )),
            )
            .unwrap(),
        (0, "ready".into(), "cold".into(), 0)
    );
    drop(database);
    let restarted = crate::database::open_database(&directory.database()).unwrap();
    let restored = restarted.bootstrap_snapshot().unwrap();
    assert_eq!(restored.session_id, Some(turn.session_id));
    assert_eq!(restored.messages.len(), 2);
}

fn simulator_state(database: &Database) -> (i64, i64, i64, i64) {
    database.connection().query_row(
        "SELECT (SELECT COUNT(*) FROM agent_sessions WHERE chat_id='chat-a'), (SELECT COUNT(*) FROM turns WHERE chat_id='chat-a'), (SELECT COUNT(*) FROM items WHERE chat_id='chat-a'), (SELECT projection_revision FROM chats WHERE id='chat-a')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap()
}
