use sage_workbench_store::{SavedThreadView, SettingsStore};

fn view(name: &str, status: &str) -> SavedThreadView {
    SavedThreadView {
        name: name.into(),
        status: status.into(),
        project: Some("p1".into()),
        query: "cart".into(),
        layout: "By project".into(),
        has_pull_request: status == "Done",
        host_filter: None,
    }
}

#[test]
fn saved_views_survive_a_restart_replace_by_name_and_stay_bounded() {
    let dir = std::env::temp_dir().join(format!("sage-views-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.sqlite");
    let store = SettingsStore::open(&path).unwrap();
    store.save_thread_view(&view("Mine", "Open")).unwrap();
    store.save_thread_view(&view("Mine", "Done")).unwrap();
    assert!(store.save_thread_view(&view("  ", "Open")).is_err());
    drop(store);

    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.saved_thread_views().unwrap(), [view("Mine", "Done")]);
    for index in 1..50 {
        let name = format!("View {index}");
        store.save_thread_view(&view(&name, "All")).unwrap();
    }
    assert!(store.save_thread_view(&view("One more", "All")).is_err());
    let mut tagged = view("Mine", "All");
    tagged.host_filter = Some("host-abc".into());
    store.save_thread_view(&tagged).unwrap();
    assert_eq!(
        store.saved_thread_views().unwrap()[0]
            .host_filter
            .as_deref(),
        Some("host-abc")
    );
    store.save_thread_view(&view("Mine", "All")).unwrap();
    assert!(store.rename_saved_thread_view("Mine", "View 1").is_err());
    store.rename_saved_thread_view("Mine", " Yours ").unwrap();
    assert_eq!(store.saved_thread_views().unwrap()[0], view("Yours", "All"));
    store.delete_saved_thread_view("Yours").unwrap();
    store.save_thread_view(&view("One more", "All")).unwrap();
    assert_eq!(store.saved_thread_views().unwrap().len(), 50);
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn saved_views_of_every_older_version_keep_their_choices() {
    for (column, value, layout, has_pull_request) in [
        ("", "", "List", false),
        (", layout TEXT NOT NULL", ",'Board'", "Board", false),
        (", has_pull_request INTEGER NOT NULL", ",1", "List", true),
    ] {
        let dir = std::env::temp_dir().join(format!("sage-views-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE saved_thread_views (name TEXT PRIMARY KEY, status TEXT NOT NULL,
                   project TEXT, query TEXT NOT NULL{column}) STRICT;
                 INSERT INTO saved_thread_views VALUES ('Mine','Open','p1','cart'{value});"
            ))
            .unwrap();
        let store = SettingsStore::open(&path).unwrap();
        let expected = SavedThreadView {
            layout: layout.into(),
            has_pull_request,
            ..view("Mine", "Open")
        };
        assert_eq!(store.saved_thread_views().unwrap(), [expected]);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
