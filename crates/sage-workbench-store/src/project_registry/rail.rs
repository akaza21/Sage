use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use sage_domain::project::{AgentRailChat, ProjectListItem};

use sage_project::MAX_PROJECTS;

pub(super) const MAX_AGENT_RAIL_CHATS_PER_PROJECT: i64 = 8;
/// Bounded archived-thread head loaded per project during Bootstrap (#1426).
/// Full archive navigation uses `page_thread_summaries` / `page_archived_threads`.
pub const MAX_BOOTSTRAP_RAIL_ARCHIVED: usize = 8;

const RAIL_RECENCY_ORDER: &str =
    "w.pinned DESC, COALESCE(c.updated_at, w.updated_at, 0) DESC, w.position, w.id";

const RAIL_POSITION_ORDER: &str = "w.pinned DESC, w.position, w.id";

const RAIL_CHAT_TABS: &str = "FROM workbench_tabs w
         LEFT JOIN chat_tabs ct ON ct.project_id = w.project_id AND ct.tab_id = w.id
         LEFT JOIN chats c ON c.project_id = ct.project_id AND c.id = ct.chat_id
         WHERE w.kind = 'chat' AND COALESCE(json_extract(w.metadata_json,'$.ephemeral'),0)=0
           AND NOT EXISTS (
             SELECT 1 FROM delegated_subthreads ds
             WHERE ds.project_id = w.project_id AND ds.child_chat_id = COALESCE(c.id, w.id)
           )";

pub(crate) const MAX_RAIL_CHATS: usize = sage_core::limits::LIMITS.durable.chats_per_project
    as usize
    + crate::private_chat::MAX_UNSCOPED_CHATS as usize
    + (MAX_PROJECTS as usize - 1) * 2 * MAX_AGENT_RAIL_CHATS_PER_PROJECT as usize;

fn rail_chat_set() -> String {
    let private_chats = crate::private_chat::visible_chat_set();
    format!(
        "(WITH private_chats AS {private_chats}
          SELECT ranked.project_id AS project_id, ranked.tab_id AS tab_id, ranked.id AS id
          FROM (
            SELECT w.project_id AS project_id, w.id AS tab_id, c.id AS id,
                   ROW_NUMBER() OVER (PARTITION BY w.project_id ORDER BY {RAIL_RECENCY_ORDER}) AS by_recency,
                   ROW_NUMBER() OVER (PARTITION BY w.project_id ORDER BY {RAIL_POSITION_ORDER}) AS by_position
            {RAIL_CHAT_TABS}
              AND (w.project_id IN (SELECT id FROM projects WHERE kind='user')
                OR w.id IN (SELECT id FROM private_chats))
          ) ranked
          WHERE ranked.project_id IS (SELECT active_project_id FROM app_state WHERE singleton = 1)
             OR ranked.tab_id IN (SELECT id FROM private_chats)
             OR ranked.by_recency <= {MAX_AGENT_RAIL_CHATS_PER_PROJECT}
             OR ranked.by_position <= {MAX_AGENT_RAIL_CHATS_PER_PROJECT})"
    )
}

pub(crate) fn rail_chat_ids(connection: &Connection) -> AppResult<Vec<String>> {
    let ids = connection.values(&format!("SELECT tab_id FROM {}", rail_chat_set()), [])?;
    Ok(ids)
}

pub(super) fn load_project_list(connection: &Connection) -> AppResult<Vec<ProjectListItem>> {
    let mut projects = connection.rows(
        "SELECT p.id, p.name, COUNT(r.id), p.last_opened_at, (SELECT absolute_path
                FROM project_roots WHERE project_id=p.id ORDER BY ordinal LIMIT 1)
         FROM projects p
         LEFT JOIN project_roots r ON r.project_id = p.id
         WHERE p.kind='user'
         GROUP BY p.id
         ORDER BY p.created_at DESC, p.id
         LIMIT ?1",
        [MAX_PROJECTS + 1],
        |row| {
            Ok(ProjectListItem {
                id: row.get(0)?,
                name: row.get(1)?,
                parent_path: row.get::<_, Option<String>>(4)?.and_then(|path| {
                    std::path::Path::new(&path)
                        .parent()
                        .map(|parent| parent.to_string_lossy().into_owned())
                }),
                root_count: row.get::<_, i64>(2)? as u32,
                last_opened_at: row.get(3)?,
                worktree_deleted: false,
                rail_chats: Vec::new(),
                rail_archived: Vec::new(),
            })
        },
    )?;
    let ordered = |order| {
        connection
            .prepare(&format!(
                "{} ORDER BY {order} LIMIT ?2",
                rail_chat_columns()
            ))
            .db()
    };
    let mut orders = [ordered(RAIL_RECENCY_ORDER)?, ordered(RAIL_POSITION_ORDER)?];
    for project in &mut projects {
        if project.id.is_empty() || project.id.len() > 512 {
            continue;
        }
        for order in &mut orders {
            let chats = order
                .query_map(
                    params![project.id, MAX_AGENT_RAIL_CHATS_PER_PROJECT],
                    read_rail_chat,
                )
                .db()?;
            for chat in chats {
                let chat = chat.db()?;
                if !chat.id.is_empty()
                    && chat.id.len() <= 512
                    && !chat.title.contains('\0')
                    && !project.rail_chats.iter().any(|held| held.id == chat.id)
                {
                    project.rail_chats.push(chat);
                }
            }
        }
        project.rail_archived = crate::chat_rows::archived_chats_page_in(
            connection,
            &project.id,
            MAX_BOOTSTRAP_RAIL_ARCHIVED,
        )?;
    }
    Ok(projects)
}

const RAIL_ACTIVE_SUBAGENT_COUNT: &str = "COALESCE((
    SELECT COUNT(*) FROM delegated_subthreads ds
    WHERE ds.project_id = w.project_id
      AND ds.parent_chat_id = COALESCE(c.id, w.id)
      AND ds.lifecycle IN ('queued','starting','running','waiting')
), 0)";

fn rail_chat_columns() -> String {
    let finished_at = crate::chat_queries::CHAT_FINISHED_AT;
    let last_binding = crate::chat_queries::CHAT_LAST_BINDING_ID;
    format!(
        "SELECT w.id, w.title, w.pinned, w.position, w.status,
                COALESCE(c.updated_at, w.updated_at), {finished_at}, {last_binding},
                {RAIL_ACTIVE_SUBAGENT_COUNT}, json_extract(w.metadata_json,'$.parentChatId')
         {RAIL_CHAT_TABS} AND w.project_id = ?1"
    )
}

fn read_rail_chat(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentRailChat> {
    Ok(AgentRailChat {
        id: row.get(0)?,
        title: row.get(1)?,
        pinned: row.get::<_, i64>(2)? != 0,
        position: row.get(3)?,
        status: row.get(4)?,
        updated_at: row.get(5)?,
        finished_at: row.get(6)?,
        last_binding_id: row.get(7)?,
        active_subagent_count: row.get::<_, i64>(8)?.max(0) as u32,
        parent_chat_id: row.get(9)?,
    })
}
