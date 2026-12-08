use super::*;

#[test]
fn stalled_optional_snapshots_keep_their_slots_until_actual_worker_exit() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    };
    let workers = Arc::new(tokio::sync::Semaphore::new(4));
    let (release, blocked) = sync_channel(4);
    let blocked = Arc::new(Mutex::new(blocked));
    let (started_sender, started_receiver) = sync_channel(4);
    let (exited_sender, exited_receiver) = sync_channel(4);
    let started = std::time::Instant::now();
    for _index in 0..4 {
        let blocked = blocked.clone();
        let entered = started_sender.clone();
        let exited = exited_sender.clone();
        assert!(
            bounded_snapshot_with(workers.clone(), Duration::from_millis(20), move || {
                entered.send(()).unwrap();
                blocked
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                exited.send(()).unwrap();
                None
            })
            .is_none()
        );
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(workers.available_permits(), 0);
    let called = Arc::new(AtomicBool::new(false));
    let fifth = called.clone();
    assert!(
        bounded_snapshot_with(workers.clone(), Duration::from_millis(20), move || {
            fifth.store(true, Ordering::Release);
            None
        })
        .is_none()
    );
    assert!(!called.load(Ordering::Acquire));
    for _index in 0..4 {
        release.send(()).unwrap();
    }
    for _index in 0..4 {
        exited_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while workers.available_permits() != 4 && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(workers.available_permits(), 4);
    let restored = called.clone();
    assert!(
        bounded_snapshot_with(workers, Duration::from_secs(1), move || {
            restored.store(true, Ordering::Release);
            None
        })
        .is_none()
    );
    assert!(called.load(Ordering::Acquire));
}

#[test]
fn staging_never_charges_more_than_the_reserved_payload_even_for_fallback() {
    #[derive(Debug)]
    struct TestAnchor;
    impl sage_db::database::PathAnchor for TestAnchor {
        fn verify_path(&self, _: &std::path::Path) -> sage_core::error::AppResult<()> {
            Ok(())
        }
    }
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE acp_turn_workspace_changes(session_id TEXT,client_intent_id TEXT,root_path TEXT,root_id TEXT,baseline_json TEXT,terminal_json TEXT,result_json TEXT,payload_bytes INTEGER);").unwrap();
    connection.execute("INSERT INTO acp_turn_workspace_changes VALUES('session','intent','root','root',?1,NULL,NULL,100)",["x".repeat(92)]).unwrap();
    let database = sage_db::database::Database::open(
        std::path::Path::new(":memory:"),
        connection,
        TestAnchor,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(250),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap();
    let job = CaptureJob {
        session: "session".to_owned(),
        key: "intent".to_owned(),
        root: "root".to_owned(),
        before: None,
        ambiguous: false,
        baseline_failed: false,
        baseline_pending: false,
        skip_capture: false,
    };
    sage_acp_store::save_terminal_workspace_json(
        &database,
        &job.session,
        &job.key,
        "{}",
        &untracked_json().unwrap(),
    )
    .unwrap();
    let result: (bool,i64) = database.connection().query_row("SELECT terminal_json IS NULL,length(baseline_json)+length(root_path)+length(root_id)+coalesce(length(terminal_json),0) FROM acp_turn_workspace_changes",[],|row| Ok((row.get(0)?,row.get(1)?))).unwrap();
    assert_eq!(result, (true, 100));
}
