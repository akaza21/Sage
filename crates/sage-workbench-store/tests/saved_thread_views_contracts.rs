use sage_workbench_store::{SavedThreadView, SettingsStore};

fn view(name: &str, status: &str) -> SavedThreadView {
    SavedThreadView {
        name: name.into(),
        status: status.into(),
        project: Some("p1".into()),
        query: "cart".into(),
        has_pull_request: status == "Done",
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
    store.save_thread_view(&view("Mine", "All")).unwrap();
    store.delete_saved_thread_view("Mine").unwrap();
    store.save_thread_view(&view("One more", "All")).unwrap();
    assert_eq!(store.saved_thread_views().unwrap().len(), 50);
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}
