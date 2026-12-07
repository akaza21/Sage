use super::*;
use crate::turn_workspace::{capture, freeze_session_for_test, invalidate_active, settle_terminal};
use rusqlite::{Connection, params};
use sage_acp_store::store::workspace_settle::MAX_ACTIVE_BASELINES;
use sage_core::limits::LIMITS;

fn connection(path: &Path) -> Connection {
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
    connection
}

fn remember(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    mark: Option<WorkspaceMark>,
) -> Result<bool, StoreError> {
    workspace_settle::remember_serialized(
        connection,
        session,
        key,
        root_id,
        root,
        baseline_json(mark),
    )
}

fn remember_pending(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
) -> Result<bool, StoreError> {
    workspace_settle::remember_serialized(
        connection,
        session,
        key,
        root_id,
        root,
        Some(crate::turn_workspace::PENDING_BASELINE_JSON.to_owned()),
    )
}

fn publish_baseline(
    connection: &Connection,
    session: &str,
    key: &str,
    mark: Option<WorkspaceMark>,
) -> Result<(), StoreError> {
    workspace_settle::publish_baseline_serialized(
        connection,
        session,
        key,
        baseline_json(mark),
        crate::turn_workspace::FAILED_BASELINE_JSON,
    )
}

fn publish_baseline_failure(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<(), StoreError> {
    workspace_settle::publish_baseline_failure(
        connection,
        session,
        key,
        crate::turn_workspace::FAILED_BASELINE_JSON,
    )
}

fn forget_unprepared(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    workspace_settle::forget_unprepared(connection, session, key)
}

fn load(
    connection: &Connection,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    workspace_settle::load_workspace_changes(connection, session, key, root_id)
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

fn terminal(connection: &mut Connection, session: &str, key: &str) {
    connection.execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) SELECT ?3,?1,?2,NULL WHERE NOT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND client_intent_id=?2)",params![session,key,format!("turn-{session}-{key}")]).unwrap();
    freeze_session_for_test(connection, session).unwrap();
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
    let mut database = connection(&path);
    remember(
        &mut database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    std::fs::write(repo.join("a.txt"), "A").unwrap();
    terminal(&mut database, "a", "first");
    std::fs::write(repo.join("b.txt"), "B after A finished").unwrap();
    drop(database);
    let mut reopened = connection(&path);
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
    let transaction = reopened.transaction().unwrap();
    settle_terminal(&transaction, "a").unwrap();
    transaction.commit().unwrap();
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
    let mut database = connection(Path::new(":memory:"));
    remember(
        &mut database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    remember(
        &mut database,
        "b",
        "second",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    std::fs::write(repo.join("shared.txt"), "Cannot attribute").unwrap();
    terminal(&mut database, "a", "first");
    terminal(&mut database, "b", "second");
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
    let mut database = connection(Path::new(":memory:"));
    remember(
        &mut database,
        "a",
        "long",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    for ordinal in 0..70 {
        let key = format!("other-{ordinal}");
        remember(
            &mut database,
            "b",
            &key,
            "other-root",
            Path::new("elsewhere"),
            None,
        )
        .unwrap();
        terminal(&mut database, "b", &key);
    }
    std::fs::write(repo.join("long.txt"), "Still tracked").unwrap();
    remember(
        &mut database,
        "a",
        "long",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    terminal(&mut database, "a", "long");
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
    let mut database = connection(&path);
    remember(
        &mut database,
        "a",
        "unfinished",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    database
        .execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('t-unfinished','a','unfinished',NULL)", [])
        .unwrap();
    drop(database);
    std::fs::write(repo.join("after-restart.txt"), "External edits").unwrap();
    let mut reopened = connection(&path);
    invalidate_active(&reopened).unwrap();
    reopened
        .execute("UPDATE turns SET terminal_at=2", [])
        .unwrap();
    let transaction = reopened.transaction().unwrap();
    settle_terminal(&transaction, "a").unwrap();
    transaction.commit().unwrap();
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
    let mut database = connection(Path::new(":memory:"));
    for ordinal in 0..MAX_ACTIVE_BASELINES {
        remember(
            &mut database,
            "a",
            &format!("active-{ordinal}"),
            "root",
            Path::new("repo"),
            None,
        )
        .unwrap();
    }
    assert!(
        remember(
            &mut database,
            "b",
            "overflow",
            "root",
            Path::new("repo"),
            None
        )
        .is_err()
    );
    let count: i64 = database
        .query_row(
            "SELECT COUNT(*) FROM acp_turn_workspace_changes WHERE result_json IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, MAX_ACTIVE_BASELINES);
    assert!(forget_unprepared(&database, "a", "active-0").unwrap());
    remember(
        &mut database,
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
    let mut database = connection(Path::new(":memory:"));
    remember(
        &mut database,
        "a",
        "first",
        "root",
        &repo,
        Some(baseline(&repo)),
    )
    .unwrap();
    database
        .execute("INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('t-first','a','first',NULL)", [])
        .unwrap();
    remember(&mut database, "b", "second", "root", &repo, None).unwrap();
    std::fs::write(repo.join("a.txt"), "A changed while B captured").unwrap();
    terminal(&mut database, "a", "first");
    publish_baseline(&database, "b", "second", Some(baseline(&repo))).unwrap();
    std::fs::write(repo.join("b.txt"), "B").unwrap();
    terminal(&mut database, "b", "second");
    assert!(!load(&database, "a", "first", "root").unwrap().tracked);
    assert!(!load(&database, "b", "second", "root").unwrap().tracked);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn terminal_summary_only_releases_reserved_payload_even_at_the_global_limit() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let mut database = connection(Path::new(":memory:"));
    remember(
        &mut database,
        "a",
        "limited",
        "root",
        Path::new("repo"),
        None,
    )
    .unwrap();
    database
        .execute(
            "UPDATE acp_store_usage SET shared_payload_bytes=?1",
            [LIMITS.durable.shared_payload_bytes_global as i64],
        )
        .unwrap();
    terminal(&mut database, "a", "limited");
    let charged: i64 = database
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
    let mut database = connection(&root.join("ledger.sqlite"));
    assert!(!remember(&mut database, "absent", "intent", "root", &root, None).unwrap());
    let usage: i64 = database
        .query_row(
            "SELECT shared_payload_bytes FROM acp_store_usage",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(usage, 0);
    assert_eq!(
        database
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
    let mut connection = connection(Path::new(":memory:"));
    remember(
        &mut connection,
        "a",
        "unsupported",
        "root",
        Path::new("repo"),
        None,
    )
    .unwrap();
    terminal(&mut connection, "a", "unsupported");
    assert_eq!(
        load(&connection, "a", "unsupported", "root").unwrap(),
        TurnWorkspaceChanges::untracked()
    );
    remember(
        &mut connection,
        "a",
        "failed",
        "root",
        Path::new("repo"),
        None,
    )
    .unwrap();
    publish_baseline_failure(&connection, "a", "failed").unwrap();
    terminal(&mut connection, "a", "failed");
    assert_eq!(
        load(&connection, "a", "failed", "root").unwrap(),
        TurnWorkspaceChanges::incomplete()
    );
}

#[test]
fn pending_baseline_settles_incomplete_and_forget_reports_whether_row_was_deleted() {
    let mut connection = connection(Path::new(":memory:"));
    remember_pending(&mut connection, "a", "in-flight", "root", Path::new("repo")).unwrap();
    connection
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-in-flight','a','in-flight',NULL)",
            [],
        )
        .unwrap();
    assert!(!forget_unprepared(&connection, "a", "in-flight").unwrap());
    terminal(&mut connection, "a", "in-flight");
    assert_eq!(
        load(&connection, "a", "in-flight", "root").unwrap(),
        TurnWorkspaceChanges::incomplete()
    );

    remember_pending(
        &mut connection,
        "a",
        "unprepared",
        "root",
        Path::new("repo"),
    )
    .unwrap();
    assert!(forget_unprepared(&connection, "a", "unprepared").unwrap());
    assert!(!forget_unprepared(&connection, "a", "unprepared").unwrap());
}

#[test]
fn publish_baseline_refuses_clean_mark_when_turn_already_recorded_mutating_activity() {
    let _capture_guard = crate::turn_workspace::capture_test_lock();
    let root = root();
    let repo = root.join("repo");
    let mut database = connection(Path::new(":memory:"));

    remember_pending(&mut database, "a", "tainted-tool", "root", &repo).unwrap();
    database
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-tool','a','tainted-tool',NULL)",
            [],
        )
        .unwrap();
    database
        .execute(
            "INSERT INTO items(session_id,turn_id,kind) VALUES('a','turn-tool','toolCall')",
            [],
        )
        .unwrap();
    std::fs::write(repo.join("post-edit.txt"), "edited before baseline").unwrap();
    publish_baseline(&database, "a", "tainted-tool", Some(baseline(&repo))).unwrap();
    let saved: Option<String> = database
        .query_row(
            "SELECT baseline_json FROM acp_turn_workspace_changes WHERE session_id='a' AND client_intent_id='tainted-tool'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved.as_deref(), Some(super::super::FAILED_BASELINE_JSON));
    terminal(&mut database, "a", "tainted-tool");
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
        remember_pending(&mut database, "a", key, "root", &repo).unwrap();
        database
            .execute(
                "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES(?1,'a',?2,NULL)",
                rusqlite::params![turn_id, key],
            )
            .unwrap();
        database
            .execute(
                "INSERT INTO session_facts(session_id,turn_id,kind) VALUES('a',?1,?2)",
                rusqlite::params![turn_id, fact_kind],
            )
            .unwrap();
        publish_baseline(&database, "a", key, Some(baseline(&repo))).unwrap();
        let saved_fact: Option<String> = database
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
        terminal(&mut database, "a", key);
        assert_eq!(
            load(&database, "a", key, "root").unwrap(),
            TurnWorkspaceChanges::incomplete()
        );
    }

    remember_pending(&mut database, "a", "clean-text", "root", &repo).unwrap();
    database
        .execute(
            "INSERT INTO turns(id,session_id,client_intent_id,terminal_at) VALUES('turn-text','a','clean-text',NULL)",
            [],
        )
        .unwrap();
    database
        .execute(
            "INSERT INTO items(session_id,turn_id,kind) VALUES('a','turn-text','text')",
            [],
        )
        .unwrap();
    database
        .execute(
            "INSERT INTO session_facts(session_id,turn_id,kind) VALUES('a','turn-text','sendIntent')",
            [],
        )
        .unwrap();
    publish_baseline(&database, "a", "clean-text", Some(baseline(&repo))).unwrap();
    std::fs::write(repo.join("after-clean-baseline.txt"), "tracked").unwrap();
    terminal(&mut database, "a", "clean-text");
    let clean = load(&database, "a", "clean-text", "root").unwrap();
    assert!(clean.tracked);
    assert!(!clean.truncated);
    assert_eq!(clean.changes.len(), 1);
    assert_eq!(clean.changes[0].relative_path, "after-clean-baseline.txt");
    std::fs::remove_dir_all(root).unwrap();
}
