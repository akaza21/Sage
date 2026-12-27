use super::*;
use crate::chat::lifecycle::create::ChatCreateStore;
use crate::project_registry::create::ProjectCreateStore;
use crate::test_support::{TestProject, find_tab, new_tab};
use rusqlite::types::Value;
use sage_core::limits::LIMITS;
use sage_domain::{chat::WorkbenchTab, project::ProjectSwitchRequest};

#[test]
fn browser_tabs_and_selection_survive_a_restart_beside_the_chat() {
    let store = TestProject::new();
    store.add_turn(&store.chat_id, "chat beside browser", "kept answer");
    let mut layout = store.layout();
    layout.tabs.push(WorkbenchTab {
        browser_url: Some("https://claude.ai/docs/audit".into()),
        owner_chat_id: Some(store.chat_id.clone()),
        ..new_tab("browser-1", "browser", 1)
    });
    layout.tabs.push(WorkbenchTab {
        browser_url: Some("https://github.com/".into()),
        ..new_tab("browser-pinned", "browser", 2)
    });
    layout.active_tab_id = Some("browser-1".into());
    layout.selected_resource = Some(store.resource("README.md"));
    store.database.persist_project_layout(&layout).unwrap();

    let store = store.reopen();
    let restored = store.snapshot();
    assert_eq!(restored.active_tab_id.as_deref(), Some("browser-1"));
    assert_eq!(restored.selected_resource, layout.selected_resource);
    let owned = find_tab(&restored.tabs, "browser-1");
    let pinned = find_tab(&restored.tabs, "browser-pinned");
    assert_eq!(owned.status.as_deref(), Some("closed"));
    assert_eq!(owned.browser_url, layout.tabs[1].browser_url);
    assert_eq!(owned.owner_chat_id.as_ref(), Some(&store.chat_id));
    assert_eq!(pinned.browser_url, layout.tabs[2].browser_url);
    assert_eq!(pinned.owner_chat_id, None);
    assert_eq!(
        store.texts(&store.chat_id),
        ["chat beside browser", "kept answer"]
    );
}

#[test]
fn a_file_deleted_meanwhile_stays_open_only_while_it_holds_unsaved_text() {
    let store = TestProject::new();
    let mut tabs = store.layout().tabs;
    for name in ["gone.txt", "unsaved.txt"] {
        tabs.push(WorkbenchTab {
            resource: Some(store.resource(name)),
            ..new_tab(name, "file", tabs.len())
        });
    }
    store.persist_tabs(tabs, &store.chat_id).unwrap();
    let digest = "a".repeat(64);
    store.execute(
        "INSERT INTO editor_buffers(project_id,root_id,relative_path,base_fingerprint,base_byte_len,line_ending,buffer_content,buffer_byte_len,buffer_fingerprint,revision,updated_at)
         SELECT project_id,id,'unsaved.txt',?1,0,'lf','text',4,?1,1,1 FROM project_roots",
        [digest],
    );

    let restored = store.reopen().snapshot();
    let files = restored.tabs.iter().filter(|tab| tab.kind == "file");
    assert_eq!(
        files.map(|tab| &tab.id).collect::<Vec<_>>(),
        ["unsaved.txt"]
    );
}

#[test]
fn closing_a_chat_tab_keeps_its_history_across_restarts() {
    let store = TestProject::new();
    store.add_turn(&store.chat_id, "persisted prompt", "persisted answer");
    let before = store.layout();
    store
        .database
        .persist_project_layout(&ProjectLayoutRequest {
            tabs: vec![],
            active_tab_id: None,
            ..before.clone()
        })
        .unwrap();
    assert_eq!(store.count("SELECT COUNT(*) FROM chat_tabs"), 0);

    let store = store.reopen();
    let closed = store.snapshot();
    assert!(closed.tabs.is_empty());
    assert_eq!(closed.active_tab_id, None);
    store.database.persist_project_layout(&before).unwrap();

    let store = store.reopen();
    assert_eq!(store.snapshot().active_tab_id, before.active_tab_id);
    assert_eq!(
        store.texts(&store.chat_id),
        ["persisted prompt", "persisted answer"]
    );
}

#[test]
fn a_new_chat_is_isolated_from_the_first_and_both_survive_a_restart() {
    let store = TestProject::new();
    let first = store.chat_id.clone();
    store.add_turn(&first, "first prompt", "first response");
    let second = store.add_chat();
    let created = store.snapshot();
    assert_eq!(created.active_tab_id.as_ref(), Some(&second));
    assert_eq!(created.tabs.len(), 2);
    assert_eq!(created.session_id, None);
    assert!(store.texts(&second).is_empty());
    store.add_turn(&second, "second prompt", "second response");

    let store = store.reopen();
    for (chat, prompt) in [(&second, "second prompt"), (&first, "first prompt")] {
        store.show_tab(chat);
        let shown = store.snapshot();
        assert!(shown.session_id.is_some(), "{prompt}");
        assert_eq!(store.texts(chat)[0], prompt);
    }
}

#[test]
fn a_full_project_refuses_another_chat_without_changing_the_layout() {
    let store = TestProject::new();
    let limit = LIMITS.durable.chats_per_project;
    store.execute(
        "UPDATE acp_project_usage SET chat_count=?1,revision=revision+1 WHERE project_id=?2",
        params![limit as i64, store.id],
    );
    let before = store.snapshot_json();
    let error = store.database.create_chat(&store.layout()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains(&format!("It can hold {limit} threads")),
        "unexpected error: {error}"
    );
    assert_eq!(store.snapshot_json(), before);
}

#[test]
fn switching_projects_keeps_each_layout_and_rolls_back_for_an_unknown_project() {
    let store = TestProject::new();
    let empty = store
        .database
        .create_named_project_if_active("Empty", &[], Some(&store.id))
        .unwrap();
    store.switch_to(&store.id);
    assert_eq!(store.snapshot().tabs[0].id, store.chat_id);
    store.switch_to(&empty.id);
    let shown = store.snapshot();
    assert_eq!(shown.project.unwrap().id, empty.id);
    assert!(shown.tabs.is_empty());
    assert_eq!(shown.active_tab_id, None);
    assert_eq!(shown.selected_root_id, None);
    store.switch_to(&store.id);

    let before = store.snapshot_json();
    let request = ProjectSwitchRequest {
        target_project_id: "missing-project".into(),
        current_layout: Some(ProjectLayoutRequest {
            tabs: vec![],
            active_tab_id: None,
            ..store.layout()
        }),
    };
    let error = store.database.switch_project(&request).unwrap_err();
    assert!(error.to_string().contains("target project does not exist"));
    assert_eq!(store.snapshot_json(), before);
}

fn project_rows(store: &TestProject, table: &str) -> Vec<Vec<Value>> {
    let connection = store.database.connection();
    let mut statement = connection
        .prepare(&format!("SELECT * FROM {table} ORDER BY 1,2"))
        .unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| {
            (0..columns).map(|column| row.get(column)).collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn inserting_a_popup_reorders_every_tab_or_none() {
    let store = TestProject::new();
    let mut tabs = store.layout().tabs;
    for (position, id) in ["opener", "following", "tail"].into_iter().enumerate() {
        tabs.push(new_tab(id, "browser", position + 1));
    }
    store.persist_tabs(tabs.clone(), &store.chat_id).unwrap();
    let tables = ["workbench_tabs", "project_layouts", "chat_tabs"];
    let before = tables.map(|table| project_rows(&store, table));

    tabs.insert(2, new_tab("popup", "browser", 2));
    tabs[1].title = "Updated opener".into();
    let renumber = |tabs: &mut Vec<WorkbenchTab>| {
        for (position, tab) in (0..).zip(tabs) {
            tab.position = position;
        }
    };
    renumber(&mut tabs);
    store.execute(
        "CREATE TEMP TRIGGER fail_last_tab BEFORE UPDATE OF position ON workbench_tabs
         WHEN NEW.id='tail' AND NEW.position=4
           AND EXISTS(SELECT 1 FROM workbench_tabs WHERE id='popup' AND position=2)
           AND EXISTS(SELECT 1 FROM workbench_tabs WHERE title='Updated opener')
         BEGIN SELECT RAISE(ABORT,'failure after earlier writes'); END",
        [],
    );
    let error = store.persist_tabs(tabs.clone(), "popup").unwrap_err();
    assert!(
        error.to_string().contains("failure after earlier writes"),
        "unexpected error: {error}"
    );
    assert_eq!(tables.map(|table| project_rows(&store, table)), before);
    store.execute("DROP TRIGGER fail_last_tab", []);

    let mut reversed = tabs.clone();
    reversed.reverse();
    renumber(&mut reversed);
    for requested in [&tabs, &tabs, &reversed] {
        store.persist_tabs(requested.clone(), "popup").unwrap();
        let restored = store.snapshot();
        assert_eq!(restored.active_tab_id.as_deref(), Some("popup"));
        let order = |tabs: &[WorkbenchTab]| -> Vec<_> {
            tabs.iter()
                .map(|tab| (tab.id.clone(), tab.position))
                .collect()
        };
        assert_eq!(order(&restored.tabs), order(requested));
    }
}

#[test]
fn a_project_opens_when_its_open_chat_has_more_than_5000_items() {
    let store = TestProject::new();
    let session = store.add_turn(&store.chat_id, "first", "last");
    store.execute(
        "WITH RECURSIVE added(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM added WHERE n<5000)
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,
               created_at,updated_at,terminal_at)
             SELECT 'long-'||n,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal+n+1,
               origin,'usage',lifecycle,payload_json,payload_bytes,payload_digest,
               created_at,updated_at,terminal_at
             FROM items,added WHERE ordinal=0",
        [],
    );
    store.execute(
        "UPDATE acp_session_usage SET item_count=item_count+5000 WHERE session_id=?1",
        [&session],
    );

    let snapshot = store.snapshot();

    assert_eq!(snapshot.active_tab_id, Some(store.chat_id));
}
