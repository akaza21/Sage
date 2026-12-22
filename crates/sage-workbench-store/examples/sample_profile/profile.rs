use std::error::Error;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{DatabaseAcpStore, open_migrated_database};
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ProjectLayoutRequest, RenameChatRequest};
use sage_workbench_store::{
    ChatCreateStore, ChatRenameStore, ProjectCreateStore, READER_BUSY_TIMEOUT,
};
use serde_json::{Value, json};

use crate::turn::LiveTurn;

pub(crate) type Outcome<T> = Result<T, Box<dyn Error>>;

const MARKER: &str = "sage-sample-profile";
const MINUTE: i64 = 60_000;
const PROJECTS: [(&str, usize); 6] = [
    ("Storefront", 48),
    ("mobile-app", 30),
    ("Data pipeline", 19),
    (
        "customer-support-knowledge-base-migration-and-search-relevance-2026",
        5,
    ),
    ("Empty project", 0),
    ("New idea", 0),
];

const TASKS: [&str; 9] = [
    "Fix the redirect after signing in",
    "Add an export button",
    "Speed up the search results",
    "Why does the nightly job fail?",
    "Remove the old settings page",
    "Write tests for refunds",
    "Größe und Währung richtig anzeigen",
    "検索結果の並び順を直す",
    "Review the retry logic, explain which failures it hides, and propose a smaller version",
];
const AREAS: [&str; 4] = ["checkout", "the admin area", "the API", "billing"];

fn waiting_threads() -> [(usize, &'static str, Option<Value>); 6] {
    let permission = |category: &str, summary: &str, reason: &str| {
        Some(json!({
            "category": category, "summary": summary, "reason": reason,
            "offeredOptionKinds": ["allow_once", "allow_always", "reject_once"],
        }))
    };
    let question = |questions: Value| {
        Some(json!({
            "category": "other", "summary": "The agent has a question",
            "userInput": { "questions": questions },
        }))
    };
    [
        (
            0,
            "Run the full test suite",
            permission("execute", "cargo test --workspace", "Checks the change"),
        ),
        (
            0,
            "Rename the orders table everywhere, including the reports that other teams read",
            permission(
                "edit",
                "migrations/2026_12_rename_orders_to_customer_orders_and_update_views.sql",
                "Renames the table and updates 14 views that read it",
            ),
        ),
        (
            1,
            "Pick a color for the badge",
            question(json!([{
                "id": "color", "header": "Badge", "kind": "choice", "allowsOther": true,
                "question": "Which color should the unread badge use?",
                "options": [
                    { "label": "Blue", "description": "Matches the other badges" },
                    { "label": "Red", "description": "Stands out more" },
                ],
            }])),
        ),
        (
            1,
            "Plan the offline mode",
            Some(json!({
                "category": "switchMode", "summary": "Plan: offline mode in three steps",
                "isPlanApproval": true,
            })),
        ),
        (
            2,
            "Set up the import",
            question(json!([
                { "id": "source", "header": "Source", "question": "Where does the file come from?" },
                { "id": "note", "header": "Note", "question": "Anything to skip?", "optional": true },
            ])),
        ),
        (2, "Rebuild the daily report", None),
    ]
}

pub(crate) fn create(folder: &Path) -> Outcome<String> {
    if folder.exists() {
        return Err(format!("{} already exists; name a new folder", folder.display()).into());
    }
    let profile = folder.join("profile");
    fs::create_dir_all(&profile)?;
    fs::write(folder.join(MARKER), "")?;
    let database = open(&profile)?;
    let mut projects = Vec::new();
    for (name, _) in PROJECTS {
        let root = folder.join("projects").join(name);
        fs::create_dir_all(&root)?;
        fs::write(root.join("README.md"), format!("# {name}\n"))?;
        projects.push(database.create_project_from_root(&root)?.id);
    }

    let mut store = DatabaseAcpStore::new(database.clone());
    let now = now_millis()?;
    let finished: usize = PROJECTS.iter().map(|(_, count)| count).sum();
    let mut number = 0;
    for (project, (_, count)) in projects.iter().zip(PROJECTS) {
        for _ in 0..count {
            let task = TASKS[number % TASKS.len()];
            let title = format!("{task} in {}", AREAS[number / TASKS.len() % AREAS.len()]);
            let chat = add_thread(&database, project, &title)?;
            let ended = now - (number as i64 + 1) * 90 * MINUTE;
            let turn = LiveTurn::start(&mut store, project, &chat, &title, ended - 4 * MINUTE)?;
            turn.finish(
                match number % 10 {
                    4 => TurnState::Failed,
                    7 => TurnState::Interrupted,
                    _ => TurnState::Completed,
                },
                ended,
            )?;
            number += 1;
        }
    }
    let waiting = waiting_threads();
    for (project, title, _) in &waiting {
        add_thread(&database, &projects[*project], title)?;
    }
    Ok(format!(
        "Made {} threads in {} projects.\nStart Sage with SAGE_PROFILE_DIR={}",
        finished + waiting.len(),
        projects.len(),
        profile.display()
    ))
}

pub(crate) fn ask(folder: &Path) -> Outcome<String> {
    if !folder.join(MARKER).is_file() {
        return Err(format!("{} was not made by this program", folder.display()).into());
    }
    let database = open(&folder.join("profile"))?;
    let mut store = DatabaseAcpStore::new(database.clone());
    let now = now_millis()?;
    let mut open_requests = 0;
    for (_, title, request) in waiting_threads() {
        let (project, chat): (String, String) = database.connection().query_row(
            "SELECT project_id,id FROM chats WHERE title='Chat: '||?1",
            [title],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let turn = LiveTurn::start(&mut store, &project, &chat, title, now)?;
        if let Some(request) = request {
            turn.ask(request, now)?;
            open_requests += 1;
        }
    }
    Ok(format!("{open_requests} requests are open."))
}

fn open(profile: &Path) -> Outcome<Database> {
    let options = DatabaseOptions {
        reader_busy_timeout: READER_BUSY_TIMEOUT,
        storage_limits: StorageLimits::production(),
    };
    Ok(open_migrated_database(&profile.join("sage.db"), options)?)
}

fn add_thread(database: &Database, project: &str, title: &str) -> Outcome<String> {
    let layout = ProjectLayoutRequest {
        project_id: project.to_owned(),
        tabs: Vec::new(),
        active_tab_id: None,
        selected_root_id: None,
        selected_resource: None,
    };
    let chat = database.create_chat_with_parent(project, &layout, None)?;
    database.rename_chat(&RenameChatRequest {
        project_id: project.to_owned(),
        chat_id: chat.clone(),
        title: title.to_owned(),
        current_layout: layout,
    })?;
    Ok(chat)
}

fn now_millis() -> Outcome<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
