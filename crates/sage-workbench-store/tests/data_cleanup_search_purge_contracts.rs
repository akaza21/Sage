mod common;

use std::time::{Duration, Instant};

use common::TestStore;
use rusqlite::params;
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{ClientIntentId, SageChatId, SageProjectId},
    intent::BindingId,
};
use sage_acp_store::{StartSessionCommand, hex_digest, load_chat_page, start_session};
use sage_db::chat_search_index::IndexedChatItem;
use sage_domain::chat::MoveChatRequest;
use sage_workbench_store::{
    CleanupScope, ProjectChatSearchRequest, ProjectChatSearchResponse, ProjectCreateStore,
    SearchedTexts, clean_up, create_private_chat, move_chat, search_project_chats,
    set_private_chat_project,
};

#[test]
fn cleaning_up_archived_chats_also_removes_their_text_from_search() {
    let store = TestStore::new();
    let archived = store.add_chat(&store.project);
    let live = store.add_chat(&store.project);
    store.archive(&archived);
    for chat in [&archived, &live] {
        store
            .db
            .chat_search_index()
            .upsert_item(&IndexedChatItem {
                item_id: format!("item-{chat}"),
                project_id: store.project.clone(),
                chat_id: chat.clone(),
                session_id: "session".into(),
                turn_id: "turn".into(),
                created_at: 10,
                ordinal: 1,
                content: "secret nebula tokenphrase".into(),
            })
            .unwrap();
    }
    let found = || -> Vec<String> {
        let index = store.db.chat_search_index();
        let hits = index.query(&store.project, "nebula", 10).unwrap();
        hits.into_iter().map(|hit| hit.chat_id).collect()
    };
    assert_eq!(found().len(), 2);

    let outcome = clean_up(&store.db, &store.project, CleanupScope::Archived).unwrap();
    assert_eq!(outcome.deleted, [archived]);
    assert!(outcome.refusal.is_none());
    assert_eq!(found(), [live.as_str()]);

    let short = store.db.chat_search_index().query(&store.project, "NE", 10);
    assert_eq!(short.unwrap().len(), 1);
    execute(&store, "UPDATE chats SET title='Übersicht Walk 995'", []);
    let found = search(&store, "übersicht walk").results;
    assert!(found.iter().any(|hit| hit.chat_id == live));
}

fn search(store: &TestStore, query: &str) -> ProjectChatSearchResponse {
    let request = ProjectChatSearchRequest {
        project_id: store.project.clone(),
        project_generation: 0,
        expected_transition_epoch: 0,
        query: query.into(),
    };
    search_project_chats(&store.db, &request).unwrap()
}

#[test]
fn a_chat_search_waits_for_the_one_before_it() {
    let store = TestStore::new();
    let chat = store.add_chat(&store.project);
    execute(&store, "UPDATE chats SET title='Release notes'", []);
    let earlier_search = store.db.chat_search_reader();
    let response = std::thread::scope(|threads| {
        let later_search = threads.spawn(|| search(&store, "release"));
        std::thread::sleep(Duration::from_millis(400));
        drop(earlier_search);
        later_search.join().unwrap()
    });
    assert!(response.results.iter().any(|hit| hit.chat_id == chat));
    assert_eq!(response.searched, SearchedTexts::All);
}

#[test]
fn many_projects_do_not_multiply_the_time_of_a_common_phrase() {
    let store = TestStore::new();
    let index = store.db.chat_search_index();
    let add = |project: &str, count: i64| {
        let message = |n| IndexedChatItem {
            item_id: format!("{project}-{n}"),
            project_id: project.into(),
            chat_id: "chat".into(),
            session_id: "session".into(),
            turn_id: format!("turn-{n}"),
            created_at: n,
            ordinal: n,
            content: "please check the common phrase here".into(),
        };
        let messages: Vec<_> = (0..count).map(message).collect();
        index
            .upsert_batch(project, count, count, &messages)
            .unwrap();
    };
    let look = |project: &str| index.query(project, "the common phrase", 64).unwrap().len();
    let small: Vec<_> = (0..40).map(|n| format!("small-{n}")).collect();
    add("large", 20_000);
    small.iter().for_each(|project| add(project, 2));

    let started = Instant::now();
    assert_eq!(look("large"), 64);
    let large = started.elapsed();
    assert!(small.iter().all(|project| look(project) == 2));
    let all = started.elapsed();
    assert!(
        all < large * 8,
        "{large:?} for one project, {all:?} for all"
    );

    add("small-0", 3);
    assert_eq!(look("small-0"), 3);
}

#[test]
fn a_chat_is_found_by_its_title_when_the_texts_cannot_be_searched() {
    let store = TestStore::new();
    let chat = store.add_chat(&store.project);
    execute(&store, "UPDATE chats SET title='Release notes'", []);
    let index = store.db.profile_directory().unwrap().join("chat-search.db");
    let index = rusqlite::Connection::open(index).unwrap();
    index.execute("DROP TABLE chat_search_items", []).unwrap();
    let response = search(&store, "release");
    assert!(response.results.iter().any(|hit| hit.chat_id == chat));
    assert_eq!(response.searched, SearchedTexts::Failed);
}

fn add_private_chat(store: &TestStore) -> (String, String) {
    let chat = uuid::Uuid::new_v4().to_string();
    create_private_chat(&store.db, &chat).unwrap();
    (store.snapshot().project.unwrap().id, chat)
}

fn execute(store: &TestStore, sql: &str, params: impl rusqlite::Params) {
    let connection = store.db.write_connection().unwrap();
    connection.execute(sql, params).unwrap();
}

const CAPABILITIES: &str = r#"{"schemaVersion":1,"protocolVersion":"acp-1","newSession":true,"resumeSession":false,"loadSession":false,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

fn seed_finished_turn(store: &TestStore, project: &str, chat: &str) {
    seed_session(store, project, chat);
    seed_turn(store, project, chat);
}

fn seed_session(store: &TestStore, project: &str, chat: &str) {
    let digest = "a".repeat(64);
    execute(
        store,
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
         VALUES('session',?1,?2,0,'codex-app-server',?3,'external',?4,'ready','cold',0,1,1,10,10)",
        params![project, chat, digest, CAPABILITIES],
    );
    execute(
        store,
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at)
         VALUES(?1,?2,'session',1,'exited',?3,10,20)",
        params![project, chat, digest],
    );
}

fn seed_turn(store: &TestStore, project: &str, chat: &str) {
    execute(
        store,
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES('turn',?1,?2,'session',1,0,'intent','completed','correlated',1,20,20,20)",
        params![project, chat],
    );
}

fn foreign_key_violations(store: &TestStore) -> usize {
    let connection = store.db.connection();
    let mut check = connection.prepare("PRAGMA foreign_key_check").unwrap();
    check.query_map([], |_| Ok(())).unwrap().count()
}

#[test]
fn a_private_chat_moves_to_a_project_with_its_whole_history_and_stays_usable() {
    let store = TestStore::new();
    let (private, chat) = add_private_chat(&store);
    let layout = store.layout(&private);
    seed_finished_turn(&store, &private, &chat);
    let owner = params![private, chat];
    let digest = "a".repeat(64);
    let text = serde_json::json!({
        "kind": "text",
        "payload": Prompt::new("prompt", "hello").unwrap().user_payload()
    })
    .to_string();
    let fact = r#"{"kind":"note"}"#;
    execute(
        &store,
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
         VALUES(?1,?2,'session',1,10)",
        owner,
    );
    execute(
        &store,
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('item',?1,?2,'session','turn',1,0,'primary','text','completed',?3,length(?3),?4,1,20,20,20)",
        params![private, chat, text, hex_digest(text.as_bytes())],
    );
    execute(
        &store,
        "INSERT INTO session_facts(project_id,chat_id,session_id,sequence,turn_id,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
         VALUES(?1,?2,'session',1,'turn','note',?3,length(?3),?4,1,20)",
        params![private, chat, fact, hex_digest(fact.as_bytes())],
    );
    execute(
        &store,
        "INSERT INTO acp_file_change_snapshots(item_id,project_id,chat_id,session_id,turn_id,runtime_epoch,diff_ordinal,snapshot_revision,root_id,relative_path,old_blob,new_blob,old_bytes,new_bytes,content_digest,created_at)
         VALUES('item',?1,?2,'session','turn',1,0,1,'root-1','README.md',X'61',X'62',1,1,?3,25)",
        params![private, chat, digest],
    );
    execute(
        &store,
        "INSERT INTO chat_image_artifacts(id,project_id,chat_id,queue_id,session_id,turn_id,lifecycle,mime_type,width,height,full_bytes,full_sha256,thumbnail_bytes,thumbnail_sha256,label,created_at,updated_at)
         VALUES(?4,?1,?2,NULL,'session','turn','retired','image/png',16,16,32,?3,16,?3,'shot.png',25,25)",
        params![private, chat, digest, uuid::Uuid::new_v4().to_string()],
    );
    execute(
        &store,
        "INSERT INTO chat_queued_prompts(project_id,chat_id,prompts_json,updated_at) VALUES(?1,?2,'[]',25)",
        owner,
    );
    execute(
        &store,
        "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES(?1,?2,'session',1,1,?3,1,?4,?3+?4,1)",
        params![private, chat, text.len() as i64, fact.len() as i64],
    );
    let count = |sql: &str| -> i64 {
        let connection = store.db.connection();
        connection.query_row(sql, [], |row| row.get(0)).unwrap()
    };
    let triggers = "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger'";
    let triggers_before = count(triggers);

    set_private_chat_project(&store.db, &layout, &chat, Some(&store.project)).unwrap();

    for table in [
        "turns",
        "items",
        "session_facts",
        "acp_file_change_snapshots",
        "chat_image_artifacts",
        "chat_queued_prompts",
        "acp_session_usage",
    ] {
        let moved = format!(
            "SELECT COUNT(*) FROM {table} WHERE project_id='{}'",
            store.project
        );
        assert_eq!(count(&moved), 1, "{table}");
    }
    assert_eq!(count(triggers), triggers_before);
    let moving_back = store
        .db
        .connection()
        .execute("UPDATE turns SET project_id=?1", [&private]);
    assert!(moving_back.is_err(), "history is immutable after the move");
    assert_eq!(count("SELECT COUNT(*) FROM chat_session_heads"), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM agent_sessions WHERE state='closed'"),
        1
    );
    assert_eq!(foreign_key_violations(&store), 0);

    let project_id = SageProjectId::parse(&store.project).unwrap();
    let chat_id = SageChatId::parse(&chat).unwrap();
    let connection = store.db.connection();
    let page = load_chat_page(&connection, project_id.clone(), chat_id.clone(), None).unwrap();
    drop(connection);
    assert_eq!(page.turns.as_slice().len(), 1);
    start_session(
        &mut store.db.write_connection().unwrap(),
        StartSessionCommand {
            project_id,
            chat_id,
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", "codex-app-server").unwrap(),
            binding_digest: digest,
            harness_version: None,
            model_id: None,
            now_millis: 100,
        },
    )
    .expect("the moved chat starts a new session in its project");
}

#[test]
fn a_chat_moves_to_another_project_until_it_has_history() {
    let store = TestStore::new();
    let folder = sage_test_support::TestTempDir::new("sage-other-project");
    let other = store.db.create_project_from_root(&folder).unwrap().id;
    let chat = store.add_chat(&store.project);
    seed_session(&store, &store.project, &chat);
    let move_to = |from: &str, to: &str| {
        let request = MoveChatRequest {
            project_id: from.to_owned(),
            chat_id: chat.clone(),
            target_project_id: to.to_owned(),
            current_layout: store.layout(from),
        };
        move_chat(&store.db, &request).map_err(|error| error.to_string())
    };
    move_to(&store.project, &other).expect("only its agent is chosen");
    execute(
        &store,
        "INSERT INTO acp_imported_histories(session_id,history_json,created_at) VALUES('session','[]',1)",
        [],
    );
    let refused = move_to(&other, &store.project).unwrap_err();
    assert!(refused.contains("already run"), "{refused}");
    execute(&store, "DELETE FROM acp_imported_histories", []);
    seed_turn(&store, &other, &chat);
    let refused = move_to(&other, &store.project).unwrap_err();
    assert!(refused.contains("already run"), "{refused}");
    assert_eq!(foreign_key_violations(&store), 0);
}

#[test]
fn forked_delegated_and_unknown_history_is_not_moved() {
    let store = TestStore::new();
    let (private, parent) = add_private_chat(&store);
    let forked = store.add_chat(&private);
    let delegated = store.add_chat(&private);
    let layout = store.layout(&private);
    seed_finished_turn(&store, &private, &parent);
    execute(
        &store,
        "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
         VALUES(?1,?2,?1,?3,'session','turn','nativeFork',30)",
        params![private, forked, parent],
    );
    execute(
        &store,
        "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,depth,role,access_mode,workspace_mode,lifecycle,created_at,updated_at)
         VALUES(?1,?2,?3,?3,1,'worker','readOnly','readOnly','completed',30,30)",
        params![delegated, private, parent],
    );
    let refusal = |chat: &str| {
        set_private_chat_project(&store.db, &layout, chat, Some(&store.project))
            .unwrap_err()
            .to_string()
    };
    assert!(refusal(&forked).contains("forked"));
    assert!(refusal(&delegated).contains("delegated"));

    let store = TestStore::new();
    let (private, chat) = add_private_chat(&store);
    let layout = store.layout(&private);
    seed_finished_turn(&store, &private, &chat);
    execute(
        &store,
        "CREATE TABLE future_project_table(id TEXT PRIMARY KEY, project_id TEXT NOT NULL) STRICT",
        [],
    );
    let error =
        set_private_chat_project(&store.db, &layout, &chat, Some(&store.project)).unwrap_err();
    assert!(
        error.to_string().contains("future_project_table"),
        "{error}"
    );
    let owner: String = store
        .db
        .connection()
        .query_row("SELECT project_id FROM chats WHERE id=?1", [&chat], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(owner, private);
    assert_eq!(foreign_key_violations(&store), 0);
}
