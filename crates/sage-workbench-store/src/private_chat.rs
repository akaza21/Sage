use crate::{
    chat::move_chat::move_chat_in, project_registry::seed::seed_project,
    workbench::persistence::persist_layout_in,
};
use rusqlite::params;
use sage_acp_store::{insert_root, seed_empty_project};
use sage_core::{
    error::{AppError, AppResult, refuse},
    limits::LIMITS,
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt, query::Query};
use sage_domain::{
    chat::{MoveChatRequest, ProjectLayoutRequest},
    project::ProjectListItem,
};
use std::fs;
use std::sync::{Mutex, MutexGuard};
use uuid::Uuid;
mod cleanup;
pub(crate) const MAX_UNSCOPED_CHATS: i64 = 64;
const MAX_PRIVATE_PROJECTS: i64 = MAX_UNSCOPED_CHATS + 64;

static STORAGE: Mutex<()> = Mutex::new(());
pub(crate) fn lock_storage() -> MutexGuard<'static, ()> {
    STORAGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn storage_root(database: &Database) -> AppResult<std::path::PathBuf> {
    Ok(database.profile_directory()?.join("chat-workspaces"))
}

pub(crate) fn require_user_root(database: &Database, root: &std::path::Path) -> AppResult<()> {
    use sage_project::conservative_overlap_key;
    let profile = match database.profile_directory() {
        Ok(profile) => profile,
        Err(AppError::Unsupported(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    let base = profile.canonicalize()?.join("chat-workspaces");
    let base = base.canonicalize().unwrap_or(base);
    if std::path::Path::new(&conservative_overlap_key(root))
        .starts_with(conservative_overlap_key(&base))
    {
        return refuse("Sage's managed private Chat folders cannot be registered as project roots");
    }
    Ok(())
}

fn private_projects(connection: &rusqlite::Connection) -> AppResult<i64> {
    connection.value("SELECT COUNT(*) FROM projects WHERE kind='privateChat'", [])
}

fn allocate_folder(
    database: &Database,
    storage: &MutexGuard<'_, ()>,
) -> AppResult<(String, std::path::PathBuf)> {
    let project = Uuid::new_v4().to_string();
    let base = storage_root(database)?;
    fs::create_dir_all(&base)?;
    cleanup::admit_base(&base)?;
    let folder = sage_core::win32_path::simplified(&base.canonicalize()?.join(&project));
    if private_projects(&database.connection())? >= MAX_PRIVATE_PROJECTS {
        let _ = cleanup::empty_projects_with_storage(database, storage);
    }
    database.change(|transaction| {
        if private_projects(transaction)? >= MAX_PRIVATE_PROJECTS {
            return Err(AppError::ResourceLimit(
                "Private Chat storage is waiting for folder cleanup. Resolve pending folder cleanup and try again.".into(),
            ));
        }
        transaction.run(
            "INSERT INTO projects(id,name,kind,created_at,updated_at,last_opened_at)
                VALUES (?1,'Choose project','privateChat',?2,?2,?2)",
            params![project, now_millis()],
        )?;
        Ok(())
    })?;
    fs::create_dir(&folder)?;
    Ok((project, folder))
}

fn insert_in(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    folder: &std::path::Path,
    chat: Option<&str>,
) -> AppResult<()> {
    let (chats, private): (i64, i64) = transaction.one(
        "SELECT (SELECT chat_count FROM acp_store_usage WHERE singleton=1),
                (SELECT COUNT(*) FROM projects WHERE kind='privateChat')",
        [],
        |row| row.try_into(),
    )?;
    if (chat.is_some() && chats >= LIMITS.durable.chats_global as i64)
        || private > MAX_PRIVATE_PROJECTS
    {
        return Err(AppError::ResourceLimit(
            "Sage is full. Delete a thread you no longer need, then try again.".into(),
        ));
    }
    let now = now_millis();
    let root = Uuid::new_v4().to_string();
    insert_root(transaction, project, &root, folder, 0)?;
    match chat {
        Some(chat) => seed_project(transaction, project, chat, Some(&root), now),
        None => seed_empty_project(transaction, project, Some(&root), now),
    }
}

pub fn create(database: &Database, chat: &str) -> AppResult<()> {
    create_chat(database, chat, true)
}

pub fn create_in_background(database: &Database, chat: &str) -> AppResult<()> {
    create_chat(database, chat, false)
}

fn create_chat(database: &Database, chat: &str, activate: bool) -> AppResult<()> {
    if !Uuid::parse_str(chat).is_ok_and(|uuid| uuid.to_string() == chat) {
        return refuse("Chat identity must be a canonical UUID");
    }
    let storage = lock_storage();
    let (project, folder) = allocate_folder(database, &storage)?;
    let result = database.change(|transaction| {
        let previous = crate::project_registry::active_project_id(transaction)?;
        insert_in(transaction, &project, &folder, Some(chat))?;
        if !activate {
            transaction.run(
                "UPDATE app_state SET active_project_id=?1 WHERE singleton=1",
                [previous],
            )?;
        }
        Ok(())
    });
    drop(storage);
    if result.is_err() {
        let _ = fs::remove_dir(&folder);
        cleanup_empty(database);
    }
    result
}

pub fn set_project(
    database: &Database,
    current: &ProjectLayoutRequest,
    chat: &str,
    target: Option<&str>,
) -> AppResult<()> {
    let storage = lock_storage();
    require_empty_source(database, &current.project_id)?;
    let allocation = target
        .is_none()
        .then(|| allocate_folder(database, &storage))
        .transpose()?;
    let result = database.change(|transaction| {
        let source_is_private = is_internal(transaction, &current.project_id)?;
        let sessions: bool = transaction.value(
            "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE chat_id=?1)",
            [chat],
        )?;
        if sessions && (!source_is_private || target.is_none()) {
            return refuse("A Chat with a session cannot change project");
        }
        if let Some(target) = target {
            require_user_target_in(transaction, target)?;
        }
        crate::side_chat_storage::refuse_persistence(transaction, chat)?;
        persist_layout_in(transaction, current)?;
        let target = if let Some((project, folder)) = &allocation {
            insert_in(transaction, project, folder, None)?;
            if !is_internal(transaction, &current.project_id)? {
                admit_chat(transaction, project, None)?;
            }
            project.as_str()
        } else {
            target.expect("target or allocation")
        };
        let target_id = target.to_owned();
        let moved = move_chat_in(
            transaction,
            &MoveChatRequest {
                project_id: current.project_id.clone(),
                chat_id: chat.into(),
                target_project_id: target_id.clone(),
                current_layout: current.clone(),
            },
        )?;
        Ok((target_id, moved))
    });
    drop(storage);
    match result {
        Ok((target_id, moved)) => {
            for chat_id in &moved {
                if let Err(err) =
                    database
                        .artifacts()
                        .move_chat(&current.project_id, &target_id, chat_id)
                {
                    tracing::warn!(
                        source_project = %current.project_id,
                        target_project = %target_id,
                        chat_id = %chat_id,
                        error = %err,
                        "failed to move artifacts with chat"
                    );
                }
            }
            cleanup_empty(database);
            Ok(())
        }
        Err(err) => {
            if let Some((_, folder)) = allocation {
                let _ = fs::remove_dir(folder);
                cleanup_empty(database);
            }
            Err(err)
        }
    }
}

pub(crate) fn require_empty_source(database: &Database, project: &str) -> AppResult<()> {
    if is_internal(&database.connection(), project)? {
        cleanup::require_empty_folder(&storage_root(database)?.join(project))?;
    }
    Ok(())
}

pub(crate) fn is_internal(connection: &rusqlite::Connection, project: &str) -> AppResult<bool> {
    connection.value(
        "SELECT kind='privateChat' FROM projects WHERE id=?1",
        [project],
    )
}

pub fn require_user_target(database: &Database, target: &str) -> AppResult<()> {
    require_user_target_in(&database.connection(), target)
}

fn require_user_target_in(connection: &rusqlite::Connection, target: &str) -> AppResult<()> {
    let user: bool = connection.value(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND kind='user')",
        [target],
    )?;
    if !user {
        return refuse("Choose a registered user project");
    }
    Ok(())
}

pub(crate) fn admit_chat(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    parent: Option<&str>,
) -> AppResult<()> {
    if !is_internal(transaction, project)? || parent.is_some() {
        return Ok(());
    }
    let count: i64 = transaction.value(
        "SELECT COUNT(*) FROM projects p
            JOIN chats c ON c.project_id=p.id WHERE p.kind='privateChat'
            AND c.id NOT LIKE 'side-%'",
        [],
    )?;
    if count >= MAX_UNSCOPED_CHATS {
        return Err(AppError::ResourceLimit(format!(
            "Sage already has {MAX_UNSCOPED_CHATS} chats without a project, the most it can hold. \
             Archived ones count too. Delete one or choose a project, then try again."
        )));
    }
    Ok(())
}

pub fn cleanup_empty(database: &Database) {
    if let Err(error) = cleanup::empty_projects(database) {
        tracing::warn!(%error, "private Chat cleanup will retry at startup");
    }
}

pub(crate) fn visible_chat_set() -> String {
    format!(
        "(SELECT c.project_id,c.id FROM projects p JOIN chats c ON c.project_id=p.id
        WHERE p.kind='privateChat' AND c.id NOT LIKE 'side-%'
          AND NOT EXISTS (
            SELECT 1 FROM delegated_subthreads ds
            WHERE ds.project_id = c.project_id AND ds.child_chat_id = c.id
          )
        ORDER BY (p.id IS (SELECT active_project_id FROM app_state
            WHERE singleton=1)) DESC,c.updated_at DESC,c.id
        LIMIT {MAX_UNSCOPED_CHATS})"
    )
}

pub(crate) fn list(database: &Database) -> AppResult<Vec<ProjectListItem>> {
    let connection = database.connection();
    let rows = connection.rows(
        &format!(
            "SELECT p.id,p.last_opened_at,c.id,c.title,
        COALESCE(w.pinned,0),c.ordinal,w.status,c.updated_at,
        EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=c.id), {}, {},
        COALESCE((SELECT COUNT(*) FROM delegated_subthreads ds
            WHERE ds.project_id=c.project_id AND ds.parent_chat_id=c.id
            AND ds.lifecycle IN ('queued','starting','running','waiting')),0),
        json_extract(w.metadata_json,'$.parentChatId')
        FROM projects p JOIN chats c ON c.project_id=p.id
        JOIN {} owned ON owned.project_id=p.id AND owned.id=c.id
        LEFT JOIN workbench_tabs w ON w.id=c.id
        ORDER BY (p.id IS (SELECT active_project_id FROM app_state
            WHERE singleton=1)) DESC,c.updated_at DESC,c.id
        LIMIT ?1",
            crate::chat_queries::CHAT_FINISHED_AT,
            crate::chat_queries::CHAT_LAST_BINDING_ID,
            visible_chat_set()
        ),
        [MAX_UNSCOPED_CHATS],
        |row| {
            let chat_id: String = row.get(2)?;
            let title: String = row.get(3)?;
            let attached: bool = row.get(8)?;
            Ok(ProjectListItem {
                id: row.get(0)?,
                name: "".into(),
                root_count: 1,
                parent_path: None,
                last_opened_at: row.get(1)?,
                worktree_deleted: false,
                rail_chats: if attached {
                    vec![sage_domain::project::AgentRailChat {
                        id: chat_id.clone(),
                        title: title.clone(),
                        pinned: row.get(4)?,
                        position: row.get(5)?,
                        status: row.get(6)?,
                        updated_at: row.get(7)?,
                        finished_at: row.get(9)?,
                        last_binding_id: row.get(10)?,
                        active_subagent_count: row.get::<_, i64>(11)?.max(0) as u32,
                        parent_chat_id: row.get(12)?,
                    }]
                } else {
                    vec![]
                },
                rail_archived: if attached {
                    vec![]
                } else {
                    vec![sage_domain::chat::ArchivedChatSummary {
                        id: chat_id,
                        title,
                        other_chats: 0,
                        updated_at: row.get(7)?,
                    }]
                },
            })
        },
    )?;
    let mut groups: Vec<ProjectListItem> = Vec::new();
    for row in rows {
        if let Some(group) = groups.iter_mut().find(|group| group.id == row.id) {
            group.rail_chats.extend(row.rail_chats);
            group.rail_archived.extend(row.rail_archived);
        } else {
            groups.push(row);
        }
    }
    Ok(groups)
}
