use super::create::ChatCreateStore;
use super::*;
use crate::test_support::{TestProject, find_tab};
use sage_domain::project::BootstrapSnapshot;

fn rename(store: &TestProject, chat_id: &str, title: &str) -> AppResult<()> {
    rename_chat(
        &store.database,
        &RenameChatRequest {
            project_id: store.id.clone(),
            chat_id: chat_id.into(),
            title: title.into(),
            current_layout: store.layout(),
        },
    )
}

fn open_tabs(snapshot: &BootstrapSnapshot) -> serde_json::Value {
    serde_json::json!([snapshot.active_tab_id, snapshot.tabs])
}

#[test]
fn a_requested_chat_id_survives_a_restart_and_never_replaces_another_chat() {
    let store = TestProject::new();
    let layout = store.layout();
    let chat_id = uuid::Uuid::new_v4().to_string();
    let create = |id: &str| {
        store
            .database
            .create_chat_with_identity(&store.id, &layout, None, Some(id))
    };
    assert_eq!(create(&chat_id).unwrap(), chat_id);
    store.add_turn(&chat_id, "kept question", "kept answer");
    for invalid in [store.chat_id.as_str(), chat_id.as_str(), "side-invalid", ""] {
        assert!(create(invalid).is_err(), "{invalid:?}");
    }
    let created = store.snapshot();
    assert_eq!(created.active_tab_id, Some(chat_id.clone()));
    assert_eq!(created.tabs.len(), 2);
    let store = store.reopen();
    assert_eq!(open_tabs(&store.snapshot()), open_tabs(&created));
    assert_eq!(store.texts(&chat_id), ["kept question", "kept answer"]);
}

#[test]
fn chat_titles_are_trimmed_and_bounded() {
    let longest = "\u{e9}".repeat(64);
    for (title, shown) in [
        ("  Focus  ", "Focus"),
        ("\u{feff}\u{2003} Focus \u{3000}", "Focus"),
        ("Chat: notes", "Chat: notes"),
        (&longest, &longest),
    ] {
        let stored = canonical_chat_title(title).unwrap();
        assert_eq!(stored, format!("Chat: {shown}"));
        assert_eq!(sage_acp_core::chat_display_title(&stored), shown);
    }
    for refused in ["\u{2003} \t", "line\nbreak", &"\u{e9}".repeat(65)] {
        assert!(canonical_chat_title(refused).is_err(), "{refused:?}");
    }
}

#[test]
fn rename_changes_only_the_title_or_nothing_and_survives_a_restart() {
    let store = TestProject::new();
    let first = store.chat_id.clone();
    store.add_turn(&first, "remember this prompt", "preserved answer");
    let second = store.add_chat();
    rename(&store, &first, "  Inactive focus  ").unwrap();
    let renamed = store.snapshot();
    assert_eq!(renamed.active_tab_id.as_ref(), Some(&second));
    assert_eq!(
        find_tab(&renamed.tabs, &first).title,
        "Chat: Inactive focus"
    );
    assert_eq!(find_tab(&renamed.tabs, &second).title, "Chat: Chat");

    store.show_tab(&first);
    store.execute("UPDATE chats SET updated_at=100", []);
    let mut expected = store.snapshot();
    rename(&store, &first, "Active focus").unwrap();
    for tab in &mut expected.tabs {
        if tab.id == first {
            tab.title = "Chat: Active focus".into();
        }
    }
    let expected = open_tabs(&expected);
    assert_eq!(open_tabs(&store.snapshot()), expected);
    let listed = store.listed(&store.id).rail_chats;
    let row = listed.iter().find(|chat| chat.id == first).unwrap();
    assert_eq!(row.title, "Chat: Active focus");
    assert_eq!(row.updated_at, Some(100), "a rename is not chat activity");

    let mut stale = store.layout();
    for tab in &mut stale.tabs {
        tab.title = "Chat: Stale title".into();
    }
    store.persist_tabs(stale.tabs.clone(), &first).unwrap();
    assert_eq!(open_tabs(&store.snapshot()), expected);

    store.execute(
        "CREATE TRIGGER fail_title BEFORE UPDATE OF title ON chats
         BEGIN SELECT RAISE(ABORT, 'injected rename failure'); END",
        [],
    );
    stale.active_tab_id = Some(second);
    let mut request = RenameChatRequest {
        project_id: store.id.clone(),
        chat_id: first.clone(),
        title: "Must roll back".into(),
        current_layout: stale,
    };
    assert!(rename_chat(&store.database, &request).is_err());
    assert_eq!(open_tabs(&store.snapshot()), expected);
    store.execute("DROP TRIGGER fail_title", []);

    assert!(rename(&store, &first, " \t ").is_err());
    assert!(rename(&store, "foreign-chat", "Foreign").is_err());
    request.project_id = "foreign-project".into();
    assert!(rename_chat(&store.database, &request).is_err());
    let store = store.reopen();
    assert_eq!(open_tabs(&store.snapshot()), expected);
    assert_eq!(
        store.texts(&first),
        ["remember this prompt", "preserved answer"]
    );
}
