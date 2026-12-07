use std::{fs, path::Path};

use rusqlite::params;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_domain::{
    chat::{ProjectLayoutRequest, WorkbenchTab},
    project::BootstrapSnapshot,
};
use uuid::Uuid;

use crate::{
    project_registry::create::ProjectCreateStore, session_events::SessionEventStore,
    workbench::persistence::store::WorkbenchStore,
};

pub fn database_with_project_using<E: std::fmt::Debug>(
    open: impl FnOnce(&Path) -> Result<Database, E>,
) -> (Database, String, String) {
    let database = open(Path::new(":memory:")).expect("open in-memory database");
    let root = std::env::temp_dir().join(format!("sage-bootstrap-chat-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create temp project root");
    let project = database
        .create_project_with_chat(&root)
        .expect("create project with chat");
    fs::remove_dir_all(root).expect("cleanup temp project root");
    let chat_id = database
        .bootstrap_snapshot()
        .expect("bootstrap snapshot")
        .active_tab_id
        .expect("active tab id");
    (database, project.id, chat_id)
}

pub fn seed_closed_simulator_history(
    database: &Database,
    chat_id: &str,
    user: &str,
    assistant: &str,
) -> String {
    let history = database
        .append_simulator_turn(chat_id, user, assistant)
        .expect("append simulator turn");
    let mut connection = database.write_connection().expect("write connection");
    let transaction = connection.transaction().expect("transaction");
    transaction
        .execute(
            "DELETE FROM chat_session_heads WHERE session_id=?1",
            [&history.session_id],
        )
        .expect("delete chat session head");
    let now = now_millis();
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closing',revision=revision+1,updated_at=?2
             WHERE id=?1 AND state='ready'",
            params![history.session_id, now],
        )
        .expect("mark session closing");
    transaction
        .execute(
            "UPDATE agent_sessions SET state='closed',revision=revision+1,updated_at=?2,terminal_at=?2
             WHERE id=?1 AND state='closing'",
            params![history.session_id, now],
        )
        .expect("mark session closed");
    transaction.commit().expect("commit closed history");
    history.session_id
}

pub fn layout_request_from_snapshot(snapshot: &BootstrapSnapshot) -> ProjectLayoutRequest {
    ProjectLayoutRequest {
        project_id: snapshot.project.as_ref().unwrap().id.clone(),
        tabs: snapshot.tabs.clone(),
        active_tab_id: snapshot.active_tab_id.clone(),
        selected_root_id: snapshot.selected_root_id.clone(),
        selected_resource: snapshot.selected_resource.clone(),
    }
}

pub fn browser_tab(
    id: &str,
    title: &str,
    position: i64,
    url: &str,
    owner_chat_id: Option<String>,
) -> WorkbenchTab {
    WorkbenchTab {
        id: id.into(),
        kind: "browser".into(),
        title: title.into(),
        position,
        pinned: false,
        dirty: false,
        status: None,
        updated_at: None,
        finished_at: None,
        resource: None,
        repository: None,
        diff_ref: None,
        browser_url: Some(url.into()),
        owner_chat_id,
    }
}
