//! Black-box contract tests for `PinnedAppStore` (`W52-P3-1` v2 migration keeping
//! `MAX(last_active_at)`, `W52-P3-2` `AlreadyPinned` error mapping + concurrent 2-thread
//! `toggle_url` + revision monotonicity, CRUD scope filtering, and keep-alive cap).

use rusqlite::Connection;
use sage_core::time::now_millis;
use sage_workbench_store::{
    PinnedAppAccess, PinnedAppError, PinnedAppIconKind, PinnedAppPatch, PinnedAppRecord,
    PinnedAppScope, PinnedAppStore, canonical_app_origin, default_access_for_url,
};

fn sample(id: &str, url: &str, scope: PinnedAppScope, project_id: Option<&str>) -> PinnedAppRecord {
    let (parsed, origin) = canonical_app_origin(url).unwrap();
    let now = now_millis();
    PinnedAppRecord {
        id: id.into(),
        title: format!("Title-{id}"),
        url: parsed.to_string(),
        allowed_origin: origin,
        icon_kind: PinnedAppIconKind::Monogram,
        icon_value: Some("SA".into()),
        scope,
        project_id: project_id.map(str::to_owned),
        agent_access: default_access_for_url(&parsed),
        keep_alive: false,
        sort_order: 0,
        last_active_at: now,
        created_at: now,
    }
}

#[test]
fn pinned_apps_crud_already_pinned_and_keep_alive_cap() {
    let dir = std::env::temp_dir().join(format!("sage-pins-crud-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("pins.sqlite");
    let store = PinnedAppStore::open(&db).unwrap();

    let (_, rows) = store
        .insert_and_list(
            sample(
                "app_gh",
                "https://github.com/pulls",
                PinnedAppScope::Global,
                None,
            ),
            None,
        )
        .unwrap();
    assert_eq!(rows[0].agent_access, PinnedAppAccess::ReadOnly);

    // W52-P3-2: duplicate (scope, url) returns typed AlreadyPinned, never a raw SQLite message.
    let dup = store.insert_and_list(
        sample(
            "app_gh_dup",
            "https://github.com/pulls",
            PinnedAppScope::Global,
            None,
        ),
        None,
    );
    assert!(
        matches!(dup, Err(PinnedAppError::AlreadyPinned)),
        "expected AlreadyPinned, got {dup:?}"
    );
    assert_eq!(dup.unwrap_err().to_string(), "This page is already pinned.");

    let (_, rows) = store
        .insert_and_list(
            sample(
                "app_auth",
                "https://accounts.google.com/signin",
                PinnedAppScope::Global,
                None,
            ),
            None,
        )
        .unwrap();
    assert_eq!(
        rows.iter()
            .find(|r| r.id == "app_auth")
            .unwrap()
            .agent_access,
        PinnedAppAccess::Off
    );

    store
        .insert_and_list(
            sample(
                "app_jira",
                "https://acme.atlassian.net/jira",
                PinnedAppScope::Project,
                Some("proj-1"),
            ),
            Some("proj-1"),
        )
        .unwrap();
    assert_eq!(store.list_for_project(Some("proj-1")).unwrap().1.len(), 3);
    assert_eq!(store.list_for_project(Some("proj-2")).unwrap().1.len(), 2);
    assert!(store.delete("app_auth").unwrap());
    assert_eq!(
        store.list_for_project(Some("proj-1")).unwrap().1.len(),
        2,
        "W53-P3-7: deleting app_auth must remove the row from list_for_project"
    );

    for idx in 1..=3 {
        let mut rec = sample(
            &format!("ka_{idx}"),
            &format!("https://example-{idx}.com/"),
            PinnedAppScope::Global,
            None,
        );
        rec.keep_alive = idx <= 2;
        store.insert_and_list(rec, None).unwrap();
    }
    assert!(matches!(
        store.update(
            "ka_3",
            PinnedAppPatch {
                keep_alive: Some(true),
                ..Default::default()
            },
        ),
        Err(PinnedAppError::KeepAliveLimitReached(_))
    ));
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pinned_apps_v2_migration_keeps_newest_last_active_and_concurrent_toggle_serializes() {
    let dir = std::env::temp_dir().join(format!("sage-pins-mig-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("pins.sqlite");

    // Seed a v1 schema with duplicate (project_id, url) rows having different last_active_at.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE pinned_browser_apps (
               id TEXT PRIMARY KEY,
               title TEXT NOT NULL,
               url TEXT NOT NULL,
               allowed_origin TEXT NOT NULL,
               icon_kind TEXT NOT NULL,
               icon_value TEXT,
               scope TEXT NOT NULL,
               project_id TEXT,
               agent_access TEXT NOT NULL,
               keep_alive INTEGER NOT NULL DEFAULT 0,
               sort_order INTEGER NOT NULL,
               last_active_at INTEGER NOT NULL,
               created_at INTEGER NOT NULL
             ) STRICT;
             INSERT INTO pinned_browser_apps VALUES
               ('old','Old','https://docs.rs/','https://docs.rs','monogram','O','project','p1','read_only',0,0,100,100),
               ('newest','Newest','https://docs.rs/','https://docs.rs','monogram','N','project','p1','interactive',1,1,900,200),
               ('mid','Mid','https://docs.rs/','https://docs.rs','monogram','M','project','p1','read_only',0,2,500,150);",
        )
        .unwrap();
    }

    let store = PinnedAppStore::open(&db).unwrap();
    let (_, rows) = store.list_for_project(Some("p1")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].id, "newest",
        "W52-P3-1: v2 migration must keep MAX(last_active_at)"
    );
    assert_eq!(rows[0].agent_access, PinnedAppAccess::Interactive);
    assert!(rows[0].keep_alive);

    // W52-P3-2: two concurrent threads toggling the same URL serialize via Immediate tx & rev.
    let db_a = db.clone();
    let db_b = db.clone();
    let h1 = std::thread::spawn(move || {
        PinnedAppStore::open(&db_a)
            .unwrap()
            .toggle_url(
                sample(
                    "t1",
                    "https://concurrent.example/",
                    PinnedAppScope::Project,
                    Some("p2"),
                ),
                Some("p2"),
            )
            .unwrap()
    });
    let h2 = std::thread::spawn(move || {
        PinnedAppStore::open(&db_b)
            .unwrap()
            .toggle_url(
                sample(
                    "t2",
                    "https://concurrent.example/",
                    PinnedAppScope::Project,
                    Some("p2"),
                ),
                Some("p2"),
            )
            .unwrap()
    });
    let (p1, rev1, _) = h1.join().unwrap();
    let (p2, rev2, _) = h2.join().unwrap();
    assert_ne!(p1, p2, "concurrent toggle_url must pin once and unpin once");
    assert_ne!(
        rev1, rev2,
        "concurrent commits must receive distinct monotonic revisions"
    );
    assert!(store.list_for_project(Some("p2")).unwrap().1.is_empty());

    // W54-P3-8: opening an already-migrated v2 DB must NOT take a write lock (`BEGIN IMMEDIATE`),
    // so reads succeed immediately even while another connection holds an active write transaction.
    {
        let mut writer = Connection::open(&db).unwrap();
        let _tx = writer
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let reader =
            PinnedAppStore::open(&db).expect("W54-P3-8: read open must not block on writer");
        assert_eq!(reader.list_for_project(Some("p1")).unwrap().1.len(), 1);
    }

    // Cold-boot concurrent open on a fresh SQLite DB must wait on busy_timeout before WAL switch.
    let fresh_db = dir.join("cold-boot-concurrent.sqlite");
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let p = fresh_db.clone();
            std::thread::spawn(move || PinnedAppStore::open(&p).unwrap().list_for_project(None))
        })
        .collect();
    for h in handles {
        assert!(h.join().unwrap().unwrap().1.is_empty());
    }

    // W52-P3-1: open() returns Err instead of silently falling back to :memory:.
    let bad_path = dir
        .join("missing-parent")
        .join("nested")
        .join("pins.sqlite");
    assert!(PinnedAppStore::open(&bad_path).is_err());

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
