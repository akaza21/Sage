use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use sage_domain::project::{AgentRailChat, ProjectListItem};

use sage_project::MAX_PROJECTS;

pub(super) const MAX_AGENT_RAIL_CHATS_PER_PROJECT: i64 = 8;

/// "Show more" never expands one project rail past this many chats.
pub const MAX_EXPANDED_RAIL_CHATS: usize = 200;

/// Per-project rail limits requested by "Show more"; absent projects use the
/// default preview window. Bounded by `MAX_PROJECTS` keys.
pub type RailChatLimits = std::collections::HashMap<String, usize>;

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

pub(crate) const MAX_RAIL_CHATS: usize = sage_acp_store::MAX_RESTORED_TABS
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
    let mut statement = connection
        .prepare(&format!("SELECT tab_id FROM {}", rail_chat_set()))
        .db()?;
    let ids = statement
        .query_map([], |row| row.get(0))
        .db()?
        .collect::<Result<Vec<String>, _>>()
        .db()?;
    Ok(ids)
}

pub(super) fn load_project_list(
    connection: &Connection,
    limits: &RailChatLimits,
) -> AppResult<Vec<ProjectListItem>> {
    let mut statement = connection
        .prepare(
            "SELECT p.id, p.name, COUNT(r.id), p.last_opened_at, (SELECT absolute_path FROM project_roots WHERE project_id=p.id ORDER BY ordinal LIMIT 1)
         FROM projects p
         LEFT JOIN project_roots r ON r.project_id = p.id
         WHERE p.kind='user'
         GROUP BY p.id
         ORDER BY p.created_at DESC, p.id
         LIMIT ?1",
        )
        .db()?;
    let mut projects = statement
        .query_map([MAX_PROJECTS + 1], |row| {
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
                rail_chats: Vec::new(),
                rail_chats_truncated: false,
                rail_archived: Vec::new(),
            })
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    attach_rail_chats(connection, &mut projects, limits)?;
    attach_rail_archived(connection, &mut projects)?;
    Ok(projects)
}

type RailChatRow = (
    String,
    String,
    bool,
    i64,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    u32,
);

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
                {RAIL_ACTIVE_SUBAGENT_COUNT}
         {RAIL_CHAT_TABS} AND w.project_id = ?1"
    )
}

fn read_rail_chat_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RailChatRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get::<_, i64>(2)? != 0,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get::<_, i64>(8)?.max(0) as u32,
    ))
}

fn map_rail_chat_rows(rows: Vec<RailChatRow>) -> Vec<AgentRailChat> {
    rows.into_iter()
        .filter(|(id, title, ..)| !id.is_empty() && id.len() <= 512 && !title.contains('\0'))
        .map(
            |(
                id,
                title,
                pinned,
                position,
                status,
                updated_at,
                finished_at,
                last_binding_id,
                active_subagent_count,
            )| {
                AgentRailChat {
                    id,
                    title,
                    pinned,
                    position,
                    status,
                    updated_at,
                    finished_at,
                    last_binding_id,
                    active_subagent_count,
                }
            },
        )
        .collect()
}

/// The single rail query path: recency and pinned/position order are merged so
/// position-ordered chats survive any per-project "Show more" limit.
fn attach_rail_chats(
    connection: &Connection,
    projects: &mut [ProjectListItem],
    limits: &RailChatLimits,
) -> AppResult<()> {
    let mut by_recency = connection
        .prepare(&format!(
            "{}
         ORDER BY {RAIL_RECENCY_ORDER}
         LIMIT ?2",
            rail_chat_columns()
        ))
        .db()?;
    let mut by_position = connection
        .prepare(&format!(
            "{}
         ORDER BY {RAIL_POSITION_ORDER}
         LIMIT ?2",
            rail_chat_columns()
        ))
        .db()?;
    let mut total = connection.prepare(
        "SELECT COUNT(*) FROM workbench_tabs w
         LEFT JOIN chat_tabs ct ON ct.project_id = w.project_id AND ct.tab_id = w.id
         LEFT JOIN chats c ON c.project_id = ct.project_id AND c.id = ct.chat_id
         WHERE w.project_id = ?1 AND w.kind = 'chat' AND COALESCE(json_extract(w.metadata_json,'$.ephemeral'),0)=0
           AND NOT EXISTS (
             SELECT 1 FROM delegated_subthreads ds
             WHERE ds.project_id = w.project_id AND ds.child_chat_id = COALESCE(c.id, w.id)
           )",
    ).db()?;
    for project in projects.iter_mut() {
        if project.id.is_empty() || project.id.len() > 512 {
            continue;
        }
        let default = MAX_AGENT_RAIL_CHATS_PER_PROJECT as usize;
        let limit = limits.get(&project.id).map_or(default, |limit| {
            (*limit).clamp(default, MAX_EXPANDED_RAIL_CHATS)
        });
        let mut rows = by_recency
            .query_map(params![project.id, limit as i64], read_rail_chat_row)
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        for row in by_position
            .query_map(params![project.id, limit as i64], read_rail_chat_row)
            .db()?
        {
            let row = row.db()?;
            if !rows.iter().any(|held| held.0 == row.0) {
                rows.push(row);
            }
        }
        let count: i64 = total
            .query_row(params![project.id], |row| row.get(0))
            .db()?;
        // At the expansion cap there is nothing more "Show more" can load.
        project.rail_chats_truncated = count > rows.len() as i64 && limit < MAX_EXPANDED_RAIL_CHATS;
        project.rail_chats = map_rail_chat_rows(rows);
    }
    Ok(())
}

fn attach_rail_archived(
    connection: &Connection,
    projects: &mut [ProjectListItem],
) -> AppResult<()> {
    for project in projects.iter_mut() {
        if project.id.is_empty() || project.id.len() > 512 {
            continue;
        }
        project.rail_archived = crate::chat_rows::archived_chats_in(connection, &project.id)?;
    }
    Ok(())
}
