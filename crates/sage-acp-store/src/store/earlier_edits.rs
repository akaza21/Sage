use rusqlite::{Connection, params};
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageRootId, SageTurnId,
};
use sage_db::database::Database;

use super::{
    StoreError,
    chat_fork::{forked_from, history_boundary},
    child_transcript::project_settled_children,
    history::{load_project_roots, load_turn_rows},
    history_cursor::Boundary,
    projection_decode::file_change_enrich::enrich_file_change_presentations,
    threads::{WORK_ITEMS, readable_items, turn_items_sql},
};
use crate::projection::ItemProjection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedChildState {
    pub child_thread_id: String,
    pub turn_id: String,
    pub turn_ordinal: i64,
    pub state: String,
    pub spawn_ended: bool,
    pub ended_at: Option<i64>,
}

pub fn turn_child_states(
    database: &Database,
    project: &SageProjectId,
    chat: &SageChatId,
    session: &SageAgentSessionId,
    epoch: RuntimeEpoch,
    turn: &SageTurnId,
) -> Result<Vec<RecordedChildState>, StoreError> {
    let connection = database.read_connection();
    let mut stmt = connection.prepare_cached(
        "SELECT s.native_child_thread_id,s.turn_id,s.turn_ordinal,s.state,s.spawn_ended,s.ended_at
           FROM acp_child_thread_bindings b
           JOIN acp_child_thread_states s
             ON s.native_child_thread_id=b.native_child_thread_id
            AND s.project_id=b.project_id AND s.chat_id=b.chat_id
            AND s.session_id=b.session_id AND s.runtime_epoch=b.runtime_epoch
          WHERE b.project_id=?1 AND b.chat_id=?2 AND b.session_id=?3
            AND b.runtime_epoch=?4 AND b.turn_id=?5
          ORDER BY b.item_id,s.native_child_thread_id",
    )?;
    let rows = stmt.query_map(
        params![
            project.as_str(),
            chat.as_str(),
            session.as_str(),
            epoch.get() as i64,
            turn.as_str(),
        ],
        |row| {
            Ok(RecordedChildState {
                child_thread_id: row.get(0)?,
                turn_id: row.get(1)?,
                turn_ordinal: row.get(2)?,
                state: row.get(3)?,
                spawn_ended: row.get(4)?,
                ended_at: row.get(5)?,
            })
        },
    )?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

pub fn load_oldest_turn_edits(
    database: &Database,
    project: &SageProjectId,
    oldest: &SageTurnId,
) -> Result<Vec<ItemProjection>, StoreError> {
    let connection = database.read_connection();
    let (chat, session, _) = locate(&connection, project, oldest)?;
    let roots = load_project_roots(&connection, project)?;
    let turn = [project.as_str(), &chat, &session, oldest.as_str()];
    turn_edits(&connection, turn, &roots)
}

pub fn visit_edits_before(
    database: &Database,
    (project, chat): (&SageProjectId, &SageChatId),
    oldest: &SageTurnId,
    mut visit: impl FnMut(&[ItemProjection]),
) -> Result<(), StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project)?;
    let (oldest_chat, _, boundary) = locate(&connection, project, oldest)?;
    let mut from = Some(boundary);
    let (mut chat, mut fork) = (chat.clone(), None);
    let mut is_past_page = false;
    loop {
        is_past_page |= chat.as_str() == oldest_chat;
        let mut has_more = is_past_page;
        while has_more {
            let rows;
            (rows, has_more) =
                load_turn_rows(&connection, project, &chat, from.as_ref(), fork.as_ref())?;
            for row in &rows {
                let turn = [project.as_str(), chat.as_str(), &row.session_id, &row.id];
                visit(&turn_edits(&connection, turn, &roots)?);
            }
            from = rows.last().filter(|_| has_more).map(Boundary::after);
        }
        let Some((parent, _)) = forked_from(&connection, project, &chat)? else {
            return Ok(());
        };
        fork = Some(history_boundary(&connection, project, &parent, &chat)?);
        chat = parent;
    }
}

fn locate(
    connection: &Connection,
    project: &SageProjectId,
    turn: &SageTurnId,
) -> Result<(String, String, Boundary), StoreError> {
    let found = connection.query_row(
        "SELECT t.chat_id,s.ordinal,t.ordinal,t.session_id FROM turns t
         JOIN agent_sessions s ON s.id=t.session_id WHERE t.id=?1 AND t.project_id=?2",
        [turn.as_str(), project.as_str()],
        |row| {
            let boundary = Boundary {
                session_ordinal: row.get(1)?,
                turn_ordinal: row.get(2)?,
                turn_id: turn.as_str().to_owned(),
                item_before: None,
            };
            Ok((row.get(0)?, row.get(3)?, boundary))
        },
    )?;
    Ok(found)
}

fn turn_edits(
    connection: &Connection,
    turn: [&str; 4],
    roots: &[SageRootId],
) -> Result<Vec<ItemProjection>, StoreError> {
    let mut items = connection.prepare_cached(&turn_items_sql(WORK_ITEMS))?;
    let mut items = readable_items(items.query(turn)?, roots, |_| true, usize::MAX)?;
    for item in &mut items {
        project_settled_children(connection, item)?;
    }
    enrich_file_change_presentations(&mut items, &[]);
    Ok(items)
}
