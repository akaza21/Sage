use crate::chat::lifecycle::ChatRenameStore;
use crate::chat::lifecycle::insert_new_chat;
use crate::project_registry::create::ProjectCreateStore;
use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_core::chat_title::SIDE_CHAT_ID_PREFIX;
use sage_acp_store::chat_title::{
    apply_harness_title_in, auto_title_first_prompt_in, clear_harness_title_in,
};
use sage_db::database::Database;

struct Fixture {
    root: std::path::PathBuf,
    database: Database,
    project: String,
    chat: String,
}

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("sage-harness-title-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap().id;
        let chat = database
            .bootstrap_snapshot()
            .unwrap()
            .active_tab_id
            .unwrap();
        Self {
            root,
            database,
            project,
            chat,
        }
    }

    fn harness(&self, title: &str) {
        let mut connection = self.database.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        apply_harness_title_in(&transaction, &self.project, &self.chat, title, 7).unwrap();
        transaction.commit().unwrap();
    }

    fn clear(&self) {
        let mut connection = self.database.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        clear_harness_title_in(&transaction, &self.project, &self.chat, 8).unwrap();
        transaction.commit().unwrap();
    }

    fn side_chat(mut self) -> Self {
        let mut connection = self.database.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        let side = insert_new_chat(&transaction, &self.project, true, Some(&self.chat)).unwrap();
        transaction.commit().unwrap();
        drop(connection);
        self.chat = side;
        self
    }

    fn prompt(&self, text: &str) {
        let mut connection = self.database.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        auto_title_first_prompt_in(&transaction, &self.project, &self.chat, text, 5).unwrap();
        transaction.commit().unwrap();
    }

    fn shown(&self) -> (String, String, String) {
        let connection = self.database.write_connection().unwrap();
        let (title, source) = connection
            .query_row(
                "SELECT title,title_source FROM chats WHERE id=?1",
                [&self.chat],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let tab = connection
            .query_row(
                "SELECT title FROM workbench_tabs WHERE id=(SELECT tab_id FROM chat_tabs WHERE chat_id=?1)",
                [&self.chat],
                |row| row.get(0),
            )
            .unwrap();
        (title, source, tab)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn shown(title: &str, source: &str) -> (String, String, String) {
    (title.into(), source.into(), title.into())
}

#[test]
fn harness_title_replaces_the_placeholder_and_the_prompt_title() {
    let fixture = Fixture::new();
    assert_eq!(fixture.shown(), shown("Chat: Chat", "default"));
    fixture.prompt("fix the flaky upload test\nwith details");
    assert_eq!(
        fixture.shown(),
        shown("Chat: fix the flaky upload test", "prompt")
    );
    fixture.harness("Fix flaky upload test");
    assert_eq!(
        fixture.shown(),
        shown("Chat: Fix flaky upload test", "harness")
    );
    fixture.harness("Stabilise the upload test");
    assert_eq!(
        fixture.shown(),
        shown("Chat: Stabilise the upload test", "harness")
    );
}

#[test]
fn a_harness_title_before_the_first_prompt_is_kept() {
    let fixture = Fixture::new();
    fixture.harness("Resumed session");
    fixture.prompt("a new first prompt");
    assert_eq!(fixture.shown(), shown("Chat: Resumed session", "harness"));
}

#[test]
fn placeholder_harness_titles_never_replace_a_useful_prompt_title() {
    let fixture = Fixture::new();
    fixture.prompt("Please check Sage Claude progress?");
    let expected = shown("Chat: Check Sage Claude progress", "prompt");
    for title in [
        "New chat",
        "Untitled",
        "New session",
        "  NEW\t SESSION  ",
        "Untitled chat",
        "Chat",
        "New conversation",
        "New chat...",
        "Untitled!",
        "",
        "\u{7}\u{202e}",
    ] {
        fixture.harness(title);
        assert_eq!(fixture.shown(), expected, "{title:?}");
    }
    fixture.harness("New session recovery for Sage");
    assert_eq!(
        fixture.shown(),
        shown("Chat: New session recovery for Sage", "harness")
    );
}

#[test]
fn an_existing_prompt_title_is_not_recomputed() {
    let fixture = Fixture::new();
    fixture.prompt("Previously stored first prompt title");
    fixture.prompt("Please check Sage progress");
    assert_eq!(
        fixture.shown(),
        shown("Chat: Previously stored first prompt title", "prompt")
    );
}

#[test]
fn a_chat_the_user_renamed_keeps_its_title() {
    let fixture = Fixture::new();
    fixture.harness("Harness name");
    let snapshot = fixture.database.bootstrap_snapshot().unwrap();
    fixture
        .database
        .rename_chat(&sage_domain::chat::RenameChatRequest {
            project_id: fixture.project.clone(),
            chat_id: fixture.chat.clone(),
            title: "Release notes".into(),
            current_layout: sage_domain::chat::ProjectLayoutRequest {
                project_id: fixture.project.clone(),
                tabs: snapshot.tabs,
                active_tab_id: snapshot.active_tab_id,
                selected_root_id: snapshot.selected_root_id,
                selected_resource: snapshot.selected_resource,
            },
        })
        .unwrap();
    assert_eq!(fixture.shown(), shown("Chat: Release notes", "user"));
    fixture.harness("A later harness name");
    assert_eq!(fixture.shown(), shown("Chat: Release notes", "user"));
}

#[test]
fn harness_titles_are_sanitized_and_bounded() {
    let fixture = Fixture::new();
    fixture.harness(" \u{feff}\n second line");
    assert_eq!(fixture.shown(), shown("Chat: Chat", "default"));
    fixture.harness("\u{7} Ship\u{202e}it\u{200b}\tnow\nignored");
    assert_eq!(fixture.shown(), shown("Chat: Shipit now", "harness"));
    fixture.harness(&"é".repeat(200));
    let (title, _, _) = fixture.shown();
    assert_eq!(
        title.strip_prefix("Chat: ").unwrap().len(),
        sage_acp_core::chat_title::MAX_CHAT_TITLE_BYTES
    );
}

#[test]
fn a_cleared_harness_title_without_turns_restores_the_placeholder() {
    let fixture = Fixture::new();
    fixture.harness("Resumed session");
    fixture.clear();
    assert_eq!(fixture.shown(), shown("Chat: Chat", "default"));
    fixture.harness("Named again");
    assert_eq!(fixture.shown(), shown("Chat: Named again", "harness"));
}

#[test]
fn a_cleared_side_chat_restores_the_side_chat_placeholder() {
    let fixture = Fixture::new().side_chat();
    assert!(fixture.chat.starts_with(SIDE_CHAT_ID_PREFIX));
    assert_eq!(fixture.shown(), shown("Chat: Side chat", "default"));
    fixture.harness("Side question");
    fixture.clear();
    assert_eq!(fixture.shown(), shown("Chat: Side chat", "default"));
}

#[test]
fn a_clear_only_touches_a_harness_title() {
    let fixture = Fixture::new();
    fixture.prompt("fix the flaky upload test");
    fixture.clear();
    assert_eq!(
        fixture.shown(),
        shown("Chat: fix the flaky upload test", "prompt")
    );
}

#[test]
fn manually_named_default_text_is_not_guessed_to_be_untitled() {
    let root = std::env::temp_dir().join(format!("sage-manual-title-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let snapshot = database.bootstrap_snapshot().unwrap();
    let chat = snapshot.active_tab_id.clone().unwrap();
    database
        .rename_chat(&sage_domain::chat::RenameChatRequest {
            project_id: project.id.clone(),
            chat_id: chat.clone(),
            title: "Chat".into(),
            current_layout: sage_domain::chat::ProjectLayoutRequest {
                project_id: project.id.clone(),
                tabs: snapshot.tabs,
                active_tab_id: snapshot.active_tab_id,
                selected_root_id: snapshot.selected_root_id,
                selected_resource: snapshot.selected_resource,
            },
        })
        .unwrap();
    let mut connection = database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    auto_title_first_prompt_in(
        &transaction,
        &project.id,
        &chat,
        "Do not replace my title",
        1,
    )
    .unwrap();
    let title: String = transaction
        .query_row("SELECT title FROM chats WHERE id=?1", [&chat], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(title, "Chat: Chat");
    drop(transaction);
    drop(connection);
    drop(database);
    std::fs::remove_dir_all(root).unwrap();
}
