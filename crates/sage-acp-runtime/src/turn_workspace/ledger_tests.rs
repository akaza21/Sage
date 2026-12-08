use super::*;
use crate::turn_workspace::{capture, freeze_session_for_test, settle_terminal};
use rusqlite::{Connection, params};
use sage_acp_store::{MAX_ACTIVE_BASELINES, invalidate_active};
use sage_core::limits::LIMITS;

use sage_db::database::Database;

fn connection(path: &Path) -> Database {
    #[derive(Debug)]
    struct TestAnchor;
    impl sage_db::database::PathAnchor for TestAnchor {
        fn verify_path(&self, _: &Path) -> sage_core::error::AppResult<()> {
            Ok(())
        }
    }
    let connection = Connection::open(path).unwrap();
    connection.execute_batch("CREATE TABLE IF NOT EXISTS agent_sessions(id TEXT PRIMARY KEY,project_id TEXT);
        CREATE TABLE IF NOT EXISTS turns(id TEXT,session_id TEXT,client_intent_id TEXT,terminal_at INTEGER);
        CREATE TABLE IF NOT EXISTS items(session_id TEXT,turn_id TEXT,kind TEXT);
        CREATE TABLE IF NOT EXISTS session_facts(session_id TEXT,turn_id TEXT,kind TEXT);
        CREATE TABLE IF NOT EXISTS acp_session_usage(session_id TEXT PRIMARY KEY,payload_bytes INTEGER,revision INTEGER);
        CREATE TABLE IF NOT EXISTS acp_project_usage(project_id TEXT PRIMARY KEY,payload_bytes INTEGER,revision INTEGER);
        CREATE TABLE IF NOT EXISTS acp_store_usage(singleton INTEGER PRIMARY KEY,shared_payload_bytes INTEGER,revision INTEGER);
        INSERT OR IGNORE INTO agent_sessions VALUES('a','project'),('b','project');
        INSERT OR IGNORE INTO acp_session_usage VALUES('a',0,0),('b',0,0);
        INSERT OR IGNORE INTO acp_project_usage VALUES('project',0,0);
        INSERT OR IGNORE INTO acp_store_usage VALUES(1,0,0);").unwrap();
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='acp_turn_workspace_changes')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        connection
            .execute_batch(include_str!(
                "../../../sage-acp-store/migrations/019_turn_workspace_changes.sql"
            ))
            .unwrap();
    }
    Database::open(
        path,
        connection,
        TestAnchor,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(250),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap()
}

fn remember(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    mark: Option<WorkspaceMark>,
) -> Result<bool, StoreError> {
    sage_acp_store::remember_serialized(
        database,
        false,
        session,
        key,
        root_id,
        root,
        baseline_json(mark),
    )
}

fn remember_pending(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
) -> Result<bool, StoreError> {
    sage_acp_store::remember_serialized(
        database,
        false,
        session,
        key,
        root_id,
        root,
        Some(crate::turn_workspace::PENDING_BASELINE_JSON.to_owned()),
    )
}

fn publish_baseline(
    database: &Database,
    session: &str,
    key: &str,
    mark: Option<WorkspaceMark>,
) -> Result<(), StoreError> {
    sage_acp_store::publish_baseline_serialized(
        database,
        session,
        key,
        baseline_json(mark),
        crate::turn_workspace::FAILED_BASELINE_JSON,
    )
}

fn publish_baseline_failure(
    database: &Database,
    session: &str,
    key: &str,
) -> Result<(), StoreError> {
    sage_acp_store::publish_baseline_failure(
        database,
        session,
        key,
        crate::turn_workspace::FAILED_BASELINE_JSON,
    )
}

fn forget_unprepared(database: &Database, session: &str, key: &str) -> Result<bool, StoreError> {
    sage_acp_store::forget_unprepared(database, session, key)
}

fn load(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    sage_acp_store::load_workspace_changes(database, session, key, root_id)
}

fn root() -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("sage-ledger-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("repo")).unwrap();
    assert!(
        sage_git::process::fixture_git()
            .args(["init", "-q"])
            .current_dir(root.join("repo"))
            .status()
            .unwrap()
            .success()
    );
    root.canonicalize().unwrap()
}

fn baseline(root: &Path) -> WorkspaceMark {
    sage_core::rt::block_on(capture(root)).unwrap()
}

fn terminal(database: &Database, session: &str, key: &str) {
    database.connection().execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) SELECT ?3,?1,?2,NULL WHERE NOT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND client_intent_id=?2)",params![session,key,format!("turn-{session}-{key}")]).unwrap();
    freeze_session_for_test(database, session).unwrap();
    let mut connection = database.connection();
    let transaction = connection.transaction().unwrap();
    transaction
        .execute(
            "UPDATE turns SET terminal_at=1 WHERE session_id=?1 AND client_intent_id=?2",
            params![session, key],
        )
        .unwrap();
    settle_terminal(&transaction, session).unwrap();
    transaction.commit().unwrap();
}

#[test]
fn terminal_snapshot_is_durable_and_later_chat_edits_never_rewrite_it() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let path = root.join("ledger.sqlite");
    let database = connection(&path);
    remember(
        &database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    std::fs::write(repo.join("a.txt"), "A").unwrap();
    terminal(&database, "a", "first");
    std::fs::write(repo.join("b.txt"), "B after A finished").unwrap();
    drop(database);
    let reopened = connection(&path);
    let changes = load(&reopened, "a", "first", "root").unwrap();
    assert!(changes.tracked);
    assert_eq!(
        changes
            .changes
            .iter()
            .map(|change| change.relative_path.as_str())
            .collect::<Vec<_>>(),
        ["a.txt"]
    );
    {
        let mut conn = reopened.connection();
        let transaction = conn.transaction().unwrap();
        settle_terminal(&transaction, "a").unwrap();
        transaction.commit().unwrap();
    }
    assert_eq!(load(&reopened, "a", "first", "root").unwrap(), changes);
    assert!(!load(&reopened, "a", "first", "other-root").unwrap().tracked);
    assert!(!load(&reopened, "b", "first", "root").unwrap().tracked);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn overlapping_chats_fail_closed_for_both_summaries() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let database = connection(Path::new(":memory:"));
    remember(
        &database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    remember(
        &database,
        "b",
        "second",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    std::fs::write(repo.join("shared.txt"), "Cannot attribute").unwrap();
    terminal(&database, "a", "first");
    terminal(&database, "b", "second");
    assert_eq!(
        load(&database, "a", "first", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
    assert_eq!(
        load(&database, "b", "second", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn many_later_turns_do_not_evict_an_active_baseline_and_duplicates_do_not_reset_it() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let database = connection(Path::new(":memory:"));
    remember(&database, "a", "long", "root", &repo, Some(baseline(&repo))).unwrap();
    for ordinal in 0..70 {
        let key = format!("other-{ordinal}");
        remember(
            &database,
            "b",
            &key,
            "other-root",
            Path::new("elsewhere"),
            None,
        )
        .unwrap();
        terminal(&database, "b", &key);
    }
    std::fs::write(repo.join("long.txt"), "Still tracked").unwrap();
    remember(&database, "a", "long", "root", &repo, Some(baseline(&repo))).unwrap();
    terminal(&database, "a", "long");
    assert_eq!(
        load(&database, "a", "long", "root").unwrap().changes[0].relative_path,
        "long.txt"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restart_invalidates_unfinished_attribution_without_losing_terminal_history() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let path = root.join("ledger.sqlite");
    let database = connection(&path);
    remember(
        &database,
        "a",
        "unfinished",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    database
        .connection()
        .execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('t-unfinished','a','unfinished',NULL)", [])
        .unwrap();
    drop(database);
    std::fs::write(repo.join("after-restart.txt"), "External edits").unwrap();
    let reopened = connection(&path);
    {
        let mut conn = reopened.connection();
        invalidate_active(&conn).unwrap();
        conn.execute("UPDATE turns SET terminal_at=2", []).unwrap();
        let transaction = conn.transaction().unwrap();
        settle_terminal(&transaction, "a").unwrap();
        transaction.commit().unwrap();
    }
    assert_eq!(
        load(&reopened, "a", "unfinished", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn active_baseline_capacity_fails_closed_without_discarding_existing_marks() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let database = connection(Path::new(":memory:"));
    for ordinal in 0..MAX_ACTIVE_BASELINES {
        remember(
            &database,
            "a",
            &format!("active-{ordinal}"),
            "root",
            Path::new("repo"),
            None,
        )
        .unwrap();
    }
    assert!(remember(&database, "b", "overflow", "root", Path::new("repo"), None).is_err());
    let count: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM acp_turn_workspace_changes WHERE result_json IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, MAX_ACTIVE_BASELINES);
    assert!(forget_unprepared(&database, "a", "active-0").unwrap());
    remember(
        &database,
        "b",
        "replacement",
        "root",
        Path::new("repo"),
        None,
    )
    .unwrap();
}

#[test]
fn registration_preserves_overlap_if_another_chat_finishes_during_baseline_capture() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let database = connection(Path::new(":memory:"));
    remember(
        &database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    database
        .connection()
        .execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('t-first','a','first',NULL)", [])
        .unwrap();
    remember(&database, "b", "second", "root", &repo, None).unwrap();
    std::fs::write(repo.join("a.txt"), "A changed while B captured").unwrap();
    terminal(&database, "a", "first");
    publish_baseline(&database, "b", "second", Some(baseline(&repo))).unwrap();
    std::fs::write(repo.join("b.txt"), "B").unwrap();
    terminal(&database, "b", "second");
    assert!(!load(&database, "a", "first", "root").unwrap().tracked);
    assert!(!load(&database, "b", "second", "root").unwrap().tracked);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn terminal_summary_only_releases_reserved_payload_even_at_the_global_limit() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let database = connection(Path::new(":memory:"));
    remember(&database, "a", "limited", "root", Path::new("repo"), None).unwrap();
    database
        .connection()
        .execute(
            "UPDATE acp_store_usage SET shared_payload_bytes=?1",
            [LIMITS.durable.shared_payload_bytes_global as i64],
        )
        .unwrap();
    terminal(&database, "a", "limited");
    let charged: i64 = database
        .connection()
        .query_row(
            "SELECT shared_payload_bytes FROM acp_store_usage",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(charged < LIMITS.durable.shared_payload_bytes_global as i64);
    assert_eq!(
        load(&database, "a", "limited", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
}

#[test]
fn absent_session_does_not_reserve_workspace_payload() {
    let root = root();
    let database = connection(&root.join("ledger.sqlite"));
    assert!(!remember(&database, "absent", "intent", "root", &root, None).unwrap());
    let usage: i64 = database
        .connection()
        .query_row(
            "SELECT shared_payload_bytes FROM acp_store_usage",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(usage, 0);
    assert_eq!(
        database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM acp_turn_workspace_changes",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    drop(database);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_baseline_is_incomplete_but_unsupported_workspace_has_no_notice() {
    let database = connection(Path::new(":memory:"));
    remember(
        &database,
        "a",
        "unsupported",
        "root",
        Path::new("repo"),
        None,
    )
    .unwrap();
    terminal(&database, "a", "unsupported");
    assert_eq!(
        load(&database, "a", "unsupported", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
    remember(&database, "a", "failed", "root", Path::new("repo"), None).unwrap();
    publish_baseline_failure(&database, "a", "failed").unwrap();
    terminal(&database, "a", "failed");
    assert_eq!(
        load(&database, "a", "failed", "root").unwrap(),
        TurnWorkspaceChanges::incomplete()
    );
}

#[test]
fn pending_baseline_settles_incomplete_and_forget_reports_whether_row_was_deleted() {
    let database = connection(Path::new(":memory:"));
    remember_pending(&database, "a", "in-flight", "root", Path::new("repo")).unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-in-flight','a','in-flight',NULL)",
            [],
        )
        .unwrap();
    assert!(!forget_unprepared(&database, "a", "in-flight").unwrap());
    terminal(&database, "a", "in-flight");
    assert_eq!(
        load(&database, "a", "in-flight", "root").unwrap(),
        TurnWorkspaceChanges::incomplete()
    );

    remember_pending(&database, "a", "unprepared", "root", Path::new("repo")).unwrap();
    assert!(forget_unprepared(&database, "a", "unprepared").unwrap());
    assert!(!forget_unprepared(&database, "a", "unprepared").unwrap());
}

#[test]
fn publish_baseline_refuses_clean_mark_when_turn_already_recorded_mutating_activity() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let database = connection(Path::new(":memory:"));

    remember_pending(&database, "a", "tainted-tool", "root", &repo).unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-tool','a','tainted-tool',NULL)",
            [],
        )
        .unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO items(session_id,turn_id,kind) VALUES('a','turn-tool','toolCall')",
            [],
        )
        .unwrap();
    std::fs::write(repo.join("post-edit.txt"), "edited before baseline").unwrap();
    publish_baseline(&database, "a", "tainted-tool", Some(baseline(&repo))).unwrap();
    let saved: Option<String> = database
        .connection()
        .query_row(
            "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id='a' AND client_intent_id='tainted-tool'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved.as_deref(), Some(super::super::FAILED_BASELINE_JSON));
    terminal(&database, "a", "tainted-tool");
    assert_eq!(
        load(&database, "a", "tainted-tool", "root").unwrap(),
        TurnWorkspaceChanges::incomplete()
    );

    for (key, turn_id, fact_kind) in [
        ("tainted-fact", "turn-fact", "sessionActivity"),
        (
            "tainted-edit-disp",
            "turn-edit-disp",
            "agentEditDisposition",
        ),
        ("tainted-req-state", "turn-req-state", "requestState"),
    ] {
        remember_pending(&database, "a", key, "root", &repo).unwrap();
        database
            .connection()
            .execute(
                "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES(?1,'a',?2,NULL)",
                rusqlite::params![turn_id, key],
            )
            .unwrap();
        database
            .connection()
            .execute(
                "INSERT INTO session_facts(session_id,turn_id,kind) VALUES('a',?1,?2)",
                rusqlite::params![turn_id, fact_kind],
            )
            .unwrap();
        publish_baseline(&database, "a", key, Some(baseline(&repo))).unwrap();
        let saved_fact: Option<String> = database
            .connection()
            .query_row(
                "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id='a' AND client_intent_id=?1",
                rusqlite::params![key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            saved_fact.as_deref(),
            Some(super::super::FAILED_BASELINE_JSON)
        );
        terminal(&database, "a", key);
        assert_eq!(
            load(&database, "a", key, "root").unwrap(),
            TurnWorkspaceChanges::incomplete()
        );
    }

    remember_pending(&database, "a", "clean-text", "root", &repo).unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-text','a','clean-text',NULL)",
            [],
        )
        .unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO items(session_id,turn_id,kind) VALUES('a','turn-text','text')",
            [],
        )
        .unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO session_facts(session_id,turn_id,kind) VALUES('a','turn-text','sendIntent')",
            [],
        )
        .unwrap();
    publish_baseline(&database, "a", "clean-text", Some(baseline(&repo))).unwrap();
    std::fs::write(repo.join("after-clean-baseline.txt"), "tracked").unwrap();
    terminal(&database, "a", "clean-text");
    let clean = load(&database, "a", "clean-text", "root").unwrap();
    assert!(clean.tracked);
    assert!(!clean.truncated);
    assert_eq!(clean.changes.len(), 1);
    assert_eq!(clean.changes[0].relative_path, "after-clean-baseline.txt");
    std::fs::remove_dir_all(root).unwrap();
}
