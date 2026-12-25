use rusqlite::Connection;
use sage_acp_protocol::contract::{SageRootId, SageTurnId};
use sage_db::database::Database;

use super::{
    StoreError,
    chat_fork::{forked_from, history_boundary},
    history::{load_project_roots, load_turn_rows},
    history_cursor::Boundary,
    projection_decode::file_change_enrich::enrich_file_change_presentations,
    threads::{WORK_ITEMS, readable_items, turn_items_sql},
};
use crate::projection::{AcpChatPage, ItemProjection};

pub fn load_oldest_turn_edits(
    database: &Database,
    page: &AcpChatPage,
) -> Result<Vec<ItemProjection>, StoreError> {
    let Some(oldest) = page.turns.as_slice().last() else {
        return Ok(Vec::new());
    };
    let connection = database.read_connection();
    let (chat, _) = locate(&connection, &oldest.id)?;
    let roots = load_project_roots(&connection, &page.project_id)?;
    let turn = [
        page.project_id.as_str(),
        &chat,
        oldest.session_id.as_str(),
        oldest.id.as_str(),
    ];
    turn_edits(&connection, turn, &roots)
}

pub fn visit_edits_before(
    database: &Database,
    page: &AcpChatPage,
    mut visit: impl FnMut(&[ItemProjection]),
) -> Result<(), StoreError> {
    let Some(oldest) = page.turns.as_slice().last() else {
        return Ok(());
    };
    let connection = database.read_connection();
    let project = &page.project_id;
    let roots = load_project_roots(&connection, project)?;
    let (oldest_chat, boundary) = locate(&connection, &oldest.id)?;
    let mut from = Some(boundary);
    let (mut chat, mut fork) = (page.chat_id.clone(), None);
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

fn locate(connection: &Connection, turn: &SageTurnId) -> Result<(String, Boundary), StoreError> {
    let found = connection.query_row(
        "SELECT t.chat_id,s.ordinal,t.ordinal FROM turns t
         JOIN agent_sessions s ON s.id=t.session_id WHERE t.id=?1",
        [turn.as_str()],
        |row| {
            let boundary = Boundary {
                session_ordinal: row.get(1)?,
                turn_ordinal: row.get(2)?,
                turn_id: turn.as_str().to_owned(),
                item_before: None,
            };
            Ok((row.get(0)?, boundary))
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
    enrich_file_change_presentations(&mut items, &[]);
    Ok(items)
}
