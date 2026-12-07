use std::{cell::Cell, fs, path::PathBuf};

use rusqlite::params;
use uuid::Uuid;

use super::*;
use crate::chat::lifecycle::create::ChatCreateStore;
use crate::project_registry::create::ProjectCreateStore;
use crate::settings_store::{ChatReadMark, MAX_CHAT_READ_MARKS};
use crate::workbench::persistence::store::WorkbenchStore;
use sage_domain::chat::ProjectLayoutRequest;

struct Fixture {
    base: PathBuf,
    database: Database,
    settings: SettingsStore,
    /// Seeding a chat's Turns makes it the most recently updated chat, so
    /// the rail's recency order follows seeding order.
    updates: Cell<i64>,
}

/// Later than any real creation time, so seeded chats outrank the
/// Turn-less first chat each project starts with.
const SEEDED_UPDATE_BASE: i64 = 4_000_000_000_000;

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("sage-chat-read-state-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        Self {
            base,
            database: crate::database::open_database(std::path::Path::new(":memory:")).unwrap(),
            settings: SettingsStore::in_memory().unwrap(),
            updates: Cell::new(SEEDED_UPDATE_BASE),
        }
    }

    fn project(&self, name: &str) -> (String, String) {
        let root = self.base.join(name);
        fs::create_dir_all(&root).unwrap();
        let project = self.database.create_project_with_chat(&root).unwrap();
        let chat = self
            .database
            .bootstrap_snapshot()
            .unwrap()
            .active_tab_id
            .unwrap();
        (project.id, chat)
    }

    fn background_chat(&self, project: &str) -> String {
        self.database
            .create_chat_on(project, &empty_layout(project))
            .unwrap()
    }

    fn turns(&self, project: &str, chat: &str, turns: &[(&str, Option<i64>)]) {
        let connection = self.database.connection();
        let session = format!("session-{chat}");
        connection
            .execute(
                "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
                 capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
                 VALUES(?3,?1,?2,0,'codex-app-server',?4,'{}','ready','hot',0,0,0,1,1)",
                params![project, chat, session, "a".repeat(64)],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
                 VALUES(?1,?2,?3,1,'running',1)",
                params![project, chat, session],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
                 item_bytes,fact_count,fact_bytes,payload_bytes,revision)
                 VALUES(?1,?2,?3,?4,0,0,0,0,0,0)",
                params![project, chat, session, turns.len() as i64],
            )
            .unwrap();
        self.updates.set(self.updates.get() + 1);
        connection
            .execute(
                "UPDATE chats SET updated_at=?3 WHERE project_id=?1 AND id=?2",
                params![project, chat, self.updates.get()],
            )
            .unwrap();
        for (ordinal, (state, terminal_at)) in turns.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
                     client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
                     VALUES(?4,?1,?2,?3,1,?5,?4,?6,'correlated',0,1,1,?7)",
                    params![
                        project,
                        chat,
                        session,
                        format!("{chat}-turn-{ordinal}"),
                        ordinal as i64,
                        state,
                        terminal_at
                    ],
                )
                .unwrap();
        }
    }

    fn read(&self, chat: &str, read_through: i64) {
        mark_read(
            &self.database,
            &self.settings,
            &ChatReadMark {
                chat_id: chat.into(),
                read_through,
            },
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn empty_layout(project: &str) -> ProjectLayoutRequest {
    ProjectLayoutRequest {
        project_id: project.into(),
        tabs: Vec::new(),
        active_tab_id: None,
        selected_root_id: None,
        selected_resource: None,
    }
}

fn background_projects(fixture: &Fixture, count: usize) -> Vec<String> {
    let projects = (0..count)
        .map(|index| fixture.project(&format!("project-{index}")).0)
        .collect();
    fixture.project("active");
    projects
}

#[test]
fn reading_many_other_chats_never_evicts_a_chat_the_rail_shows() {
    let fixture = Fixture::new();
    let idle = background_projects(&fixture, 1).remove(0);
    let first = fixture.background_chat(&idle);
    fixture.turns(&idle, &first, &[("completed", Some(1))]);
    fixture.read(&first, 1);
    let per_project = 60;
    let projects = background_projects(&fixture, MAX_CHAT_READ_MARKS / per_project + 1);
    let mut finished = 1_i64;
    for project in &projects {
        for _ in 0..per_project {
            let chat = fixture.background_chat(project);
            finished += 1;
            fixture.turns(project, &chat, &[("completed", Some(finished))]);
            fixture.read(&chat, finished);
        }
    }
    let marks = fixture.settings.chat_read_marks().unwrap().marks;
    assert_eq!(marks.len(), MAX_CHAT_READ_MARKS);
    assert!(marks.iter().any(|mark| mark.chat_id == first));
}

#[test]
fn private_forks_keep_read_marks_when_inactive() {
    let fixture = Fixture::new();
    let (private, first) = fixture.project("private");
    // Seed the same ownership and tab layout as a private workspace with forks.
    fixture
        .database
        .connection()
        .execute(
            "UPDATE projects SET kind='privateChat' WHERE id=?1",
            [&private],
        )
        .unwrap();
    fixture.project("active");
    let mut chats = vec![first];
    for _ in 1..17 {
        chats.push(fixture.background_chat(&private));
    }
    for chat in &chats {
        fixture.turns(&private, chat, &[("completed", Some(100))]);
    }
    let listed = fixture.database.bootstrap_snapshot().unwrap();
    assert_eq!(listed.unscoped_chats[0].rail_chats.len(), 17);
    for chat in &chats {
        fixture.read(chat, 100);
    }

    // Fill the settings capacity with newer, non-rail marks. Every visible
    // private fork must retain its mark even under eviction pressure.
    for index in 0..MAX_CHAT_READ_MARKS {
        fixture.read(&format!("gone-{index}"), 200);
    }
    let marks = fixture.settings.chat_read_marks().unwrap().marks;
    assert_eq!(marks.len(), MAX_CHAT_READ_MARKS);
    for chat in &chats {
        assert!(
            marks
                .iter()
                .any(|mark| mark.chat_id == *chat && mark.read_through == 100)
        );
    }
}
