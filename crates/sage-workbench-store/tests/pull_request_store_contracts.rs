use rusqlite::Connection;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    PullRequestChecks, PullRequestMergeable, PullRequestRecord, PullRequestReview,
    PullRequestState, SettingsStore,
};

fn seed_legacy(path: &std::path::Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE chat_pull_requests (
           chat_id TEXT NOT NULL, repo TEXT NOT NULL, number INTEGER NOT NULL, url TEXT NOT NULL,
           title TEXT, state TEXT NOT NULL, head_ref TEXT, base_ref TEXT, author TEXT,
           body_preview TEXT, fetched_at_ms INTEGER, updated_at_ms INTEGER NOT NULL,
           PRIMARY KEY (chat_id, repo, number)) STRICT;
         INSERT INTO chat_pull_requests VALUES
           ('chat-a', 'sage/app', 7, 'https://github.com/sage/app/pull/7', 'Fix', 'open', NULL, NULL, NULL, NULL, 1, 10),
           ('chat-b', 'sage/app', 7, 'https://github.com/sage/app/pull/7', NULL, 'unknown', NULL, NULL, NULL, NULL, NULL, 20),
           ('chat-a', 'sage/app', 8, 'https://github.com/sage/app/pull/8', NULL, 'merged', NULL, NULL, NULL, NULL, 1, 5),
           ('chat-b', 'sage/app', 9, 'https://github.com/sage/app/pull/9', NULL, 'closed', NULL, NULL, NULL, NULL, 1, 5);",
    )
    .unwrap();
}

fn states(store: &SettingsStore, chat: &str) -> Vec<(u64, PullRequestState)> {
    let mut rows: Vec<_> = store
        .list_chat_pull_requests(chat)
        .unwrap()
        .into_iter()
        .map(|p| (p.number, p.state))
        .collect();
    rows.sort_by_key(|(number, _)| *number);
    rows
}

#[test]
fn legacy_rows_normalize_behind_a_backup_and_one_refresh_reaches_every_chat() {
    let dir = TestTempDir::new("sage-pr-store");
    let path = dir.path().join("settings.db");
    seed_legacy(&path);

    let store = SettingsStore::open(&path).unwrap();
    assert!(
        dir.path()
            .join("settings.db.pre-pull-request-links.bak")
            .is_file()
    );
    let legacy_left: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'chat_pull_requests'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_left, 0);
    let open = PullRequestState::Open;
    assert_eq!(
        states(&store, "chat-a"),
        [(7, open), (8, PullRequestState::Merged)]
    );
    assert_eq!(
        states(&store, "chat-b"),
        [(7, open), (9, PullRequestState::Closed)]
    );

    let merged = PullRequestRecord {
        host: "github.com".into(),
        repo: "sage/app".into(),
        number: 7,
        url: "https://github.com/sage/app/pull/7".into(),
        state: PullRequestState::Merged,
        checks: Some(PullRequestChecks {
            passed: 5,
            failed: 1,
            running: 2,
        }),
        review: Some(PullRequestReview::Approved),
        additions: Some(142),
        deletions: Some(37),
        changed_files: Some(6),
        mergeable: Some(PullRequestMergeable::Conflicting),
        ..PullRequestRecord::default()
    };
    store.upsert_pull_request(&merged).unwrap();
    store
        .record_pull_request_error(&merged, "GitHub is unreachable (offline)")
        .unwrap();
    for chat in ["chat-a", "chat-b"] {
        let pr7 = store
            .list_chat_pull_requests(chat)
            .unwrap()
            .into_iter()
            .find(|p| p.number == 7)
            .unwrap();
        assert_eq!(pr7.state, PullRequestState::Merged, "{chat}");
        assert_eq!(pr7.checks, merged.checks, "{chat}");
        assert_eq!(pr7.review, merged.review, "{chat}");
        assert_eq!(
            (
                pr7.additions,
                pr7.deletions,
                pr7.changed_files,
                pr7.mergeable
            ),
            (
                Some(142),
                Some(37),
                Some(6),
                Some(PullRequestMergeable::Conflicting)
            ),
            "{chat}"
        );
        assert_eq!(
            pr7.last_error.as_deref(),
            Some("GitHub is unreachable (offline)")
        );
    }
    drop(store);

    let reopened = SettingsStore::open(&path).unwrap();
    let restored7 = reopened
        .list_chat_pull_requests("chat-b")
        .unwrap()
        .into_iter()
        .find(|p| p.number == 7)
        .unwrap();
    assert_eq!(
        (
            restored7.state,
            restored7.checks,
            restored7.review,
            restored7.additions,
            restored7.deletions,
            restored7.changed_files,
            restored7.mergeable,
        ),
        (
            PullRequestState::Merged,
            merged.checks,
            merged.review,
            Some(142),
            Some(37),
            Some(6),
            Some(PullRequestMergeable::Conflicting),
        )
    );
    reopened
        .retain_overview_chats(|chat| Ok(chat == "chat-a"))
        .unwrap();
    assert!(
        reopened
            .list_chat_pull_requests("chat-b")
            .unwrap()
            .is_empty()
    );
    assert_eq!(states(&reopened, "chat-a").len(), 2);
    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM pull_requests", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 2, "#9 lost its only link and was pruned");
}
