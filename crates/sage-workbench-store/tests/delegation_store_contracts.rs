mod common;

use common::TestStore;
use rusqlite::params;
use sage_domain::chat::ChatDeleteRequest;
use sage_workbench_store::{
    ArchivedChatDeleteStore, CreateSubthreadInput, CreateSubthreadOutcome, SubthreadState,
    SubthreadTransition, WakeMode, WorkspaceMode, cancel_descendants_in_store,
    create_delegated_subthread, insert_new_chat, is_in_archived_thread, move_subthread,
    reconcile_delegation_on_startup,
};

fn add_child(store: &TestStore, parent: &str) -> String {
    let created = create_delegated_subthread(
        &store.db,
        CreateSubthreadInput {
            project_id: &store.project,
            parent_chat_id: parent,
            parent_turn_id: None,
            title: "Child",
            initial_prompt: "Run review",
            role: "review",
            binding_id: Some("codex"),
            model_id: None,
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap();
    let CreateSubthreadOutcome::Created(child) = created else {
        panic!("expected a new child chat");
    };
    child.child_chat_id
}

fn complete(store: &TestStore, child: &str) {
    let completed = SubthreadTransition::new(&[SubthreadState::Queued], SubthreadState::Completed);
    let parent = move_subthread(&store.db, &store.project, child, completed.settling(true));
    assert!(parent.unwrap().is_some());
}

#[test]
fn a_move_whose_save_fails_is_reported() {
    let store = TestStore::new();
    let child = add_child(&store, &store.add_chat(&store.project));
    let connection = store.db.write_connection().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE owners(id INTEGER PRIMARY KEY);
             CREATE TABLE owned(id REFERENCES owners(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER fail_save AFTER UPDATE ON delegated_subthreads
             BEGIN INSERT INTO owned VALUES (1); END;",
        )
        .unwrap();
    drop(connection);
    let start = SubthreadTransition::new(&[SubthreadState::Queued], SubthreadState::Starting);
    assert!(move_subthread(&store.db, &store.project, &child, start).is_err());
}

#[test]
fn deleting_a_parent_waits_for_active_children_then_removes_all_of_them() {
    let store = TestStore::new();
    let parent = store.add_chat(&store.project);
    let other = store.add_chat(&store.project);
    let active = add_child(&store, &parent);
    let settled = add_child(&store, &parent);
    complete(&store, &settled);
    let is_archived =
        || [&parent, &settled, &other].map(|chat| is_in_archived_thread(&store.db, chat).unwrap());
    assert_eq!(is_archived(), [false; 3]);
    store.archive(&parent);
    assert_eq!(is_archived(), [true, true, false]);
    let request = ChatDeleteRequest {
        project_id: store.project.clone(),
        chat_id: parent.clone(),
    };
    let chats = || -> Vec<String> {
        let connection = store.db.connection();
        let mut statement = connection.prepare("SELECT id FROM chats").unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    assert!(store.db.delete_archived_chat(&request).is_err());
    assert_eq!(chats().len(), 4);

    let cancelled =
        cancel_descendants_in_store(&store.db, &store.project, &parent, "parentDeleted");
    assert_eq!(cancelled.unwrap(), [active]);
    store.db.delete_archived_chat(&request).unwrap();
    assert_eq!(chats(), [other]);
    let children: i64 = store
        .db
        .connection()
        .query_row("SELECT COUNT(*) FROM delegated_subthreads", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(children, 0);
}

#[test]
fn startup_settles_or_resumes_every_active_child_past_the_first_pages() {
    let store = TestStore::new();
    let mut connection = store.db.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    let add_chat = || insert_new_chat(&transaction, &store.project, false, None).unwrap();
    let parent = add_chat();
    let add = |state: &str, prompt: Option<&str>| {
        let child = add_chat();
        transaction
            .execute(
                "INSERT INTO delegated_subthreads(
                   child_chat_id,project_id,parent_chat_id,root_chat_id,depth,role,access_mode,
                   workspace_mode,lifecycle,wake_mode,initial_prompt,created_at,updated_at
                 ) VALUES (?1,?2,?3,?3,1,'review','ask','readOnly',?4,'always',?5,1,1)",
                params![child, store.project, parent, state, prompt],
            )
            .unwrap();
        child
    };
    let mut closed: Vec<_> = (0..270).map(|_| add("running", None)).collect();
    closed.push(add("queued", None));
    let resumed = add("queued", Some("Persisted prompt"));
    transaction.commit().unwrap();
    drop(connection);

    let mut report = reconcile_delegation_on_startup(&store.db, |_| false).unwrap();
    closed.sort();
    report.failed_app_closed.sort();
    assert_eq!(report.failed_app_closed, closed);
    assert_eq!(report.redispatch_queued.len(), 1);
    let queued = &report.redispatch_queued[0];
    assert_eq!(queued.child_chat_id, resumed);
    assert_eq!(queued.initial_prompt, "Persisted prompt");
    assert_eq!(queued.access_mode, "ask");
}

#[test]
fn the_rail_hides_children_and_counts_the_active_ones_on_their_parent() {
    let store = TestStore::new();
    let parent = store.add_chat(&store.project);
    let child = add_child(&store, &parent);
    let rail = || {
        let project = store.snapshot().projects.remove(0);
        let chats = project.rail_chats.into_iter();
        chats
            .map(|chat| (chat.id, chat.active_subagent_count))
            .collect::<Vec<_>>()
    };
    assert_eq!(rail(), [(parent.clone(), 1)]);
    complete(&store, &child);
    assert_eq!(rail(), [(parent, 0)]);
}
