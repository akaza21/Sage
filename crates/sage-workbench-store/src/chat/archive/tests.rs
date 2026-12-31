use super::*;
use crate::chat::lifecycle::{create::ChatCreateStore, rename_chat};
use crate::test_support::{TestProject, find_tab, new_tab};
use sage_acp_store::MAX_OPEN_TABS;
use sage_domain::chat::RenameChatRequest;

fn request(store: &TestProject, project_id: &str, chat_id: &str) -> ChatLifecycleRequest {
    ChatLifecycleRequest {
        project_id: project_id.into(),
        chat_id: chat_id.into(),
        current_layout: store.layout(),
    }
}

fn archive(store: &TestProject, chat_id: &str) -> AppResult<()> {
    let request = request(store, &store.id, chat_id);
    store.database.archive_chat(&request).map(|_| ())
}

fn restore(store: &TestProject, chat_id: &str) -> AppResult<()> {
    let request = request(store, &store.id, chat_id);
    store.database.restore_chat(&request)
}

#[test]
fn archive_and_restore_keep_history_across_restarts() {
    let store = TestProject::new();
    let first = store.chat_id.clone();
    store.add_turn(&first, "remember me", "preserved");
    let second = store.add_chat();
    store.show_tab(&first);
    let before = store.snapshot();

    archive(&store, &first).unwrap();
    let store = store.reopen();
    let archived = store.snapshot();
    assert_eq!(archived.tabs.len(), 1);
    assert_eq!(archived.active_tab_id, Some(second));
    assert_eq!(archived.archived_chats.len(), 1);
    assert_eq!(archived.archived_chats[0].id, first);
    assert_eq!(archived.archived_chats[0].title, "Chat: remember me");

    restore(&store, &first).unwrap();
    let store = store.reopen();
    let restored = store.snapshot();
    assert!(restored.archived_chats.is_empty());
    assert_eq!(restored.active_tab_id.as_ref(), Some(&first));
    assert_eq!(restored.session_id, before.session_id);
    assert_eq!(store.texts(&first), ["remember me", "preserved"]);
    assert_eq!(find_tab(&restored.tabs, &first).title, "Chat: remember me");
}

#[test]
fn archiving_the_open_chat_shows_the_next_then_the_previous_then_none() {
    let store = TestProject::new();
    let first = store.chat_id.clone();
    let second = store.add_chat();
    let third = store.add_chat();
    store.show_tab(&second);

    archive(&store, &second).unwrap();
    assert_eq!(store.snapshot().active_tab_id, Some(third.clone()));
    archive(&store, &third).unwrap();
    assert_eq!(store.snapshot().active_tab_id.as_ref(), Some(&first));

    archive(&store, &first).unwrap();
    let store = store.reopen();
    let empty = store.snapshot();
    assert_eq!((empty.tabs.len(), empty.active_tab_id), (0, None));
    restore(&store, &first).unwrap();
    assert_eq!(store.snapshot().active_tab_id.as_ref(), Some(&first));
}

#[test]
fn a_project_keeps_taking_threads_past_its_open_tab_limit() {
    let store = TestProject::new();
    let archived = store.add_chat();
    archive(&store, &archived).unwrap();
    for _ in 0..MAX_OPEN_TABS {
        store.add_chat();
    }
    restore(&store, &archived).unwrap();
    let threads = MAX_OPEN_TABS + 2;
    let store = store.reopen();
    assert_eq!(store.snapshot().tabs.len(), threads);

    let mut tabs = store.layout().tabs;
    for position in threads..=threads + MAX_OPEN_TABS {
        assert!(store.persist_tabs(tabs.clone(), &store.chat_id).is_ok());
        let id = format!("terminal-{position}");
        tabs.push(new_tab(&id, "terminal", position));
    }
    let error = store.persist_tabs(tabs, &store.chat_id).unwrap_err();
    assert!(matches!(error, AppError::ResourceLimit(_)));
}

#[test]
fn many_archived_chats_take_one_more() {
    let store = TestProject::new();
    let open = store.add_chat();
    for ordinal in 2..66 {
        store.execute(
            "INSERT INTO chats(
               id,project_id,ordinal,title,projection_revision,created_at,updated_at
             ) VALUES ('archived-'||?2,?1,?2,'Chat: old',0,2,2)",
            params![store.id, ordinal],
        );
    }
    archive(&store, &open).unwrap();
    let snapshot = store.snapshot();
    let rail_archived = &snapshot.projects[0].rail_archived;
    assert_eq!(rail_archived.len(), crate::MAX_BOOTSTRAP_RAIL_ARCHIVED);
    assert_eq!(rail_archived[0].id, open, "the newest is first");
    assert_eq!(
        snapshot.archived_chats.len(),
        crate::MAX_BOOTSTRAP_ARCHIVED_CHATS
    );
    assert_eq!(snapshot.archived_chats[0].id, open);

    let total = crate::count_thread_summaries(
        &store.database,
        sage_acp_store::ThreadSummaryScope::Archived,
        Some(&store.id),
    )
    .unwrap();
    assert_eq!(total, 65);
    let mut cursor = None;
    let mut all_ids = Vec::new();
    loop {
        let page = crate::page_thread_summaries(
            &store.database,
            &sage_acp_store::ThreadSummaryQuery {
                scope: sage_acp_store::ThreadSummaryScope::Archived,
                project_id: Some(store.id.clone()),
                cursor,
                limit: 25,
                ..Default::default()
            },
        )
        .unwrap();
        all_ids.extend(page.rows.into_iter().map(|r| r.chat_id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(all_ids.len(), 65);
    assert_eq!(all_ids[0], open);
}

#[test]
fn foreign_restore_and_storage_failures_leave_state_unchanged() {
    let store = TestProject::new();
    let first = store.chat_id.clone();
    store.add_chat();
    store.add_project("other");
    let foreign = store.snapshot().active_tab_id.unwrap();
    store.switch_to(&store.id);

    let before = store.snapshot_json();
    assert!(restore(&store, &foreign).is_err());
    assert_eq!(store.snapshot_json(), before);

    store.execute(
        "CREATE TRIGGER fail_chat_detach BEFORE DELETE ON chat_tabs
         BEGIN SELECT RAISE(ABORT, 'injected archive failure'); END",
        [],
    );
    assert!(archive(&store, &first).is_err());
    assert_eq!(store.snapshot_json(), before);
    store.execute("DROP TRIGGER fail_chat_detach", []);

    archive(&store, &first).unwrap();
    let before = store.snapshot_json();
    store.execute(
        &format!(
            "CREATE TRIGGER fail_chat_attach BEFORE INSERT ON chat_tabs WHEN NEW.chat_id='{first}'
             BEGIN SELECT RAISE(ABORT, 'injected restore failure'); END"
        ),
        [],
    );
    assert!(restore(&store, &first).is_err());
    assert_eq!(store.snapshot_json(), before);
}

#[test]
fn chats_of_a_project_in_the_background_change_without_opening_it() {
    let store = TestProject::new();
    let seeded = store.chat_id.clone();
    let open = store.add_project("open");
    let before = store.snapshot();
    archive(&store, &seeded).unwrap();
    assert!(store.listed(&store.id).rail_chats.is_empty());
    restore(&store, &seeded).unwrap();

    let created = store
        .database
        .create_chat_on(&store.id, &store.layout())
        .unwrap();
    rename_chat(
        &store.database,
        &RenameChatRequest {
            project_id: store.id.clone(),
            chat_id: created.clone(),
            title: "Research".into(),
            current_layout: store.layout(),
        },
    )
    .unwrap();
    archive(&store, &created).unwrap();
    let listed = store.listed(&store.id);
    assert_eq!(listed.rail_chats.len(), 1);
    assert_eq!(listed.rail_chats[0].id, seeded);
    assert_eq!(listed.rail_archived[0].id, created);
    assert_eq!(listed.rail_archived[0].title, "Chat: Research");

    restore(&store, &created).unwrap();
    let listed = store.listed(&store.id);
    assert!(listed.rail_chats.iter().any(|chat| chat.id == created));
    assert!(listed.rail_archived.is_empty());
    let after = store.snapshot();
    assert_eq!(after.project.unwrap().id, open.id);
    assert_eq!(after.active_tab_id, before.active_tab_id);
    assert_eq!(after.tabs.len(), before.tabs.len());
}

#[test]
fn archiving_a_chat_closes_only_its_own_browser_tabs() {
    let store = TestProject::new();
    let other = store.add_chat();
    let mut request = request(&store, &store.id, &store.chat_id);
    for (id, owner) in [
        ("browser-own", Some(&store.chat_id)),
        ("browser-other", Some(&other)),
        ("browser-pinned", None),
    ] {
        let position = request.current_layout.tabs.len();
        request.current_layout.tabs.push(WorkbenchTab {
            owner_chat_id: owner.cloned(),
            ..new_tab(id, "browser", position)
        });
    }
    request.current_layout.active_tab_id = Some("browser-own".into());
    store.database.archive_chat(&request).unwrap();

    let after = store.snapshot();
    assert_eq!(after.active_tab_id.as_ref(), Some(&other));
    let ids: Vec<_> = after.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, [other.as_str(), "browser-other", "browser-pinned"]);
}
