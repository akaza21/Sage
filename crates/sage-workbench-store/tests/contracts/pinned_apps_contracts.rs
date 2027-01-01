use rusqlite::Connection;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    PinnedAppAccess, PinnedAppError, PinnedAppIconKind, PinnedAppPatch, PinnedAppRecord,
    PinnedAppScope, PinnedAppStore, canonical_app_origin, default_access_for_url,
};

fn sample(id: &str, url: &str, project_id: Option<&str>) -> PinnedAppRecord {
    let (parsed, origin) = canonical_app_origin(url).unwrap();
    PinnedAppRecord {
        id: id.into(),
        title: format!("Title-{id}"),
        url: parsed.to_string(),
        allowed_origin: origin,
        icon_kind: PinnedAppIconKind::Monogram,
        icon_value: Some("SA".into()),
        scope: match project_id {
            Some(_) => PinnedAppScope::Project,
            None => PinnedAppScope::Global,
        },
        project_id: project_id.map(str::to_owned),
        agent_access: default_access_for_url(&parsed),
        keep_alive: false,
        sort_order: 0,
        last_active_at: 1,
        created_at: 1,
    }
}

#[test]
fn pins_are_unique_per_scope_and_limit_agent_access_and_keep_alive() {
    let dir = TestTempDir::new("sage-pins");
    let store = PinnedAppStore::open(&dir.join("pins.sqlite")).unwrap();
    let add = |record: PinnedAppRecord| store.insert_and_list(record, None);
    let access = |id: &str| {
        let (_, rows) = store.list_for_project(None).unwrap();
        rows.iter().find(|row| row.id == id).unwrap().agent_access
    };
    let count = |project: &str| store.list_for_project(Some(project)).unwrap().1.len();
    add(sample("github", "https://github.com/pulls", None)).unwrap();
    add(sample("login", "https://accounts.google.com/signin", None)).unwrap();
    assert_eq!(access("github"), PinnedAppAccess::ReadOnly);
    assert_eq!(access("login"), PinnedAppAccess::Off);
    let repeated = add(sample("again", "https://github.com/pulls", None));
    assert!(
        matches!(repeated, Err(PinnedAppError::AlreadyPinned)),
        "{repeated:?}"
    );

    add(sample(
        "jira",
        "https://acme.atlassian.net/jira",
        Some("p1"),
    ))
    .unwrap();
    assert_eq!((count("p1"), count("p2")), (3, 2));
    assert!(store.delete("login").unwrap());
    assert_eq!(count("p1"), 2);

    for index in 1..=3 {
        let url = format!("https://example-{index}.com/");
        let mut record = sample(&format!("alive-{index}"), &url, None);
        record.keep_alive = index <= 2;
        add(record).unwrap();
    }
    let third = PinnedAppPatch {
        keep_alive: Some(true),
        ..Default::default()
    };
    assert!(matches!(
        store.update("alive-3", third),
        Err(PinnedAppError::KeepAliveLimitReached(_))
    ));
}

#[test]
fn version_1_duplicates_migrate_to_the_most_recently_used_pin() {
    let dir = TestTempDir::new("sage-pins-migration");
    let path = dir.join("pins.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch(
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
    let store = PinnedAppStore::open(&path).unwrap();
    let (_, rows) = store.list_for_project(Some("p1")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "newest");
    assert_eq!(rows[0].agent_access, PinnedAppAccess::Interactive);
    assert!(rows[0].keep_alive);

    let mut writer = Connection::open(&path).unwrap();
    let _writing = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let reader = PinnedAppStore::open(&path).expect("opening must not wait for a writer");
    assert_eq!(reader.list_for_project(Some("p1")).unwrap().1.len(), 1);
}

#[test]
fn concurrent_first_opens_and_toggles_do_not_fail_or_overlap() {
    let dir = TestTempDir::new("sage-pins-concurrent");
    let path = dir.join("pins.sqlite");
    let toggles = ["t1", "t2"].map(|id| {
        let path = path.clone();
        std::thread::spawn(move || {
            let record = sample(id, "https://concurrent.example/", Some("p2"));
            let store = PinnedAppStore::open(&path).unwrap();
            store.toggle_url(record, Some("p2")).unwrap()
        })
    });
    let [(first, first_revision, _), (second, second_revision, _)] =
        toggles.map(|toggle| toggle.join().unwrap());
    assert_ne!(first, second, "one toggle pins and the other unpins");
    assert_ne!(first_revision, second_revision);
    let store = PinnedAppStore::open(&path).unwrap();
    assert!(store.list_for_project(Some("p2")).unwrap().1.is_empty());
    assert!(PinnedAppStore::open(&dir.join("missing").join("pins.sqlite")).is_err());
}
