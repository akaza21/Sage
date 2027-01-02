use rusqlite::params;
use sage_core::encoded_len::encoded_len;
use sage_db::database::Database;

use crate::projection::AcpChatPage;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageRootId},
    intent::PageCursor,
};
use sage_core::limits::LIMITS;

use super::{
    StoreError,
    facts::projection_from_i64,
    item_rows::{PrevPage, TurnRow},
    rows::Rows,
};

pub use super::item_rows::{MeasuredChatPage, PageSizeCache};

const EMPTY_TURNS_JSON_BYTES: usize = "[]".len();

/// A page whose history leaves `reserve` bytes of the page budget free for
/// what the service adds to it.
pub fn load_chat_page_reserving(
    database: &Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    cursor: Option<PageCursor>,
    reserve: usize,
) -> Result<AcpChatPage, StoreError> {
    load_chat_page_measured(database, project_id, chat_id, cursor, reserve).map(|m| m.page)
}

/// Loads a page together with its exact encoded turn sizes so callers can
/// enforce page budgets without re-serializing `page.turns`.
pub fn load_chat_page_measured(
    database: &Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    cursor: Option<PageCursor>,
    reserve: usize,
) -> Result<MeasuredChatPage, StoreError> {
    load_page_measured(
        &database.read_connection(),
        project_id,
        chat_id,
        cursor,
        reserve,
        None,
        None,
    )
}

/// Incrementally refreshes the newest page of a chat against `prev` and
/// `prev_sizes`, reusing unchanged terminal turns and unchanged items of the
/// active turn while staying strictly authoritative to SQLite.
pub fn refresh_chat_page_measured(
    database: &Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    prev: &AcpChatPage,
    prev_sizes: &PageSizeCache,
    reserve: usize,
) -> Result<MeasuredChatPage, StoreError> {
    load_page_measured(
        &database.read_connection(),
        project_id,
        chat_id,
        None,
        reserve,
        None,
        Some((prev, prev_sizes)),
    )
}

pub fn load_fork_history(
    database: &Database,
    project_id: SageProjectId,
    parent: SageChatId,
    child: SageChatId,
    cursor: Option<PageCursor>,
) -> Result<AcpChatPage, StoreError> {
    let connection = database.read_connection();
    let boundary = super::chat_fork::history_boundary(&connection, &project_id, &parent, &child)?;
    load_page_measured(
        &connection,
        project_id,
        parent,
        cursor,
        0,
        Some(&boundary),
        None,
    )
    .map(|m| m.page)
}

pub(super) fn load_page(
    connection: &rusqlite::Connection,
    project_id: SageProjectId,
    chat_id: SageChatId,
    cursor: Option<PageCursor>,
    reserve: usize,
    fork: Option<&super::chat_fork::ForkHistory>,
) -> Result<AcpChatPage, StoreError> {
    load_page_measured(connection, project_id, chat_id, cursor, reserve, fork, None).map(|m| m.page)
}

fn load_page_measured(
    connection: &rusqlite::Connection,
    project_id: SageProjectId,
    chat_id: SageChatId,
    cursor: Option<PageCursor>,
    reserve: usize,
    fork: Option<&super::chat_fork::ForkHistory>,
    prev: Option<(&AcpChatPage, &PageSizeCache)>,
) -> Result<MeasuredChatPage, StoreError> {
    let snapshot = connection.unchecked_transaction()?;
    let connection: &rusqlite::Connection = &snapshot;
    let (title, projection): (String, i64) = connection
        .cached_maybe(
            "SELECT title,projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id.as_str(), chat_id.as_str()],
        )?
        .ok_or(StoreError::Conflict("chat"))?;
    let sessions = super::history_sessions::load_sessions(connection, &project_id, &chat_id)?;
    let project_roots = load_project_roots(connection, &project_id)?;
    let current = connection
        .cached_maybe::<String>(
            "SELECT session_id FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
            params![project_id.as_str(), chat_id.as_str()],
        )?
        .map(SageAgentSessionId::parse)
        .transpose()
        .map_err(|_| StoreError::Corrupt("head session id"))?;
    let cursor = cursor
        .map(|cursor| {
            super::history_cursor::resolve(connection, &project_id, &chat_id, cursor, fork)
        })
        .transpose()?;
    let (mut turn_rows, mut has_more) =
        load_turn_rows(connection, &project_id, &chat_id, cursor.as_ref(), fork)?;
    super::history_activities::retain_bounded_turn_prefix(
        connection,
        &mut turn_rows,
        &mut has_more,
    )?;
    let (forked_from, forked_from_turn_id) =
        super::chat_fork::forked_from(connection, &project_id, &chat_id)?.unzip();
    let imported_history =
        super::native_import::imported_session_in(connection, &project_id, &chat_id, false)?
            .is_some();
    let child_projection_epoch = super::child_transcript::child_projection_epoch(
        connection,
        project_id.as_str(),
        chat_id.as_str(),
    )?;
    let session_notices = super::session_surface::notices(
        connection,
        project_id.as_str(),
        chat_id.as_str(),
        current.as_ref().map(SageAgentSessionId::as_str),
    )?;
    let mut page = AcpChatPage {
        session_config: None,
        restored_session_config: None,
        session_config_notice: None,
        goal: sage_acp_core::GoalState::Unsupported,
        // Counted as set: the service sets it after the history is sized.
        usage: true,
        session_surface: None,
        project_id,
        chat_id,
        title: SafeText::new("chatTitle", title).map_err(|_| StoreError::Corrupt("chat title"))?,
        projection_revision: projection_from_i64(projection)?,
        current_session_id: current,
        sessions: BoundedVec::new("sessions", sessions)
            .map_err(|_| StoreError::Corrupt("session page bound"))?,
        turns: BoundedVec::default(),
        next_cursor: None,
        forked_from,
        forked_from_turn_id,
        imported_history,
        child_projection_epoch,
        session_notices,
    };
    let base_page_bytes = encoded_len(&page)
        .map_err(|_| StoreError::Corrupt("chat page serialization"))?
        .saturating_add(reserve);
    let prev_page = prev
        .filter(|(prev_page, _)| {
            prev_page.project_id == page.project_id && prev_page.chat_id == page.chat_id
        })
        .map(|(prev_page, prev_sizes)| PrevPage {
            page: prev_page,
            sizes: prev_sizes,
            sessions_and_children_unchanged: sessions_compatible_for_turn_reuse(
                prev_page.sessions.as_slice(),
                page.sessions.as_slice(),
            ) && prev_page.child_projection_epoch
                == page.child_projection_epoch,
        });
    let slice = super::history_items::load(super::history_items::HistoryLoad {
        connection,
        project: &page.project_id,
        chat: &page.chat_id,
        sessions: page.sessions.as_slice(),
        rows: &turn_rows,
        has_more_turns: has_more,
        project_roots: &project_roots,
        base_page_bytes,
        prev: prev_page,
    })?;
    page.usage = false;
    page.next_cursor = slice.next_cursor;
    let shell_bytes =
        encoded_len(&page).map_err(|_| StoreError::Corrupt("chat page serialization"))?;
    let page_bytes = shell_bytes - EMPTY_TURNS_JSON_BYTES + slice.sizes.turns_bytes;
    page.turns = BoundedVec::new("turns", slice.turns)
        .map_err(|_| StoreError::Corrupt("turn page bound"))?;
    page.validate_page_bounds()
        .map_err(|_| StoreError::Corrupt("chat page ownership"))?;
    if page_bytes > LIMITS.durable.history_page_bytes as usize {
        return Err(StoreError::Capacity {
            resource: "historyPage",
            limit: LIMITS.durable.history_page_bytes,
        });
    }
    Ok(MeasuredChatPage {
        page,
        sizes: slice.sizes,
    })
}

fn sessions_compatible_for_turn_reuse(
    prev: &[crate::projection::SessionProjection],
    next: &[crate::projection::SessionProjection],
) -> bool {
    prev.len() == next.len()
        && prev.iter().zip(next).all(|(a, b)| {
            a.id == b.id
                && a.state == b.state
                && a.residency == b.residency
                && a.runtime_epoch == b.runtime_epoch
                && a.capabilities.rewind.targets == b.capabilities.rewind.targets
        })
}

pub(super) fn load_project_roots(
    connection: &rusqlite::Connection,
    project: &SageProjectId,
) -> Result<Vec<SageRootId>, StoreError> {
    let roots: Vec<String> = connection.cached_rows(
        "SELECT id FROM project_roots WHERE project_id=?1 ORDER BY ordinal,id LIMIT 9",
        [project.as_str()],
    )?;
    if roots.len() > 8 {
        return Err(StoreError::Corrupt("project root limit+1"));
    }
    // Rootless Projects are valid. Item decoding still checks each referenced
    // resource against this set, so an empty set admits no file resources.
    roots
        .into_iter()
        .map(|id| SageRootId::parse(id).map_err(|_| StoreError::Corrupt("project root id")))
        .collect()
}

pub(super) fn load_turn_rows(
    connection: &rusqlite::Connection,
    project: &SageProjectId,
    chat: &SageChatId,
    cursor: Option<&super::history_cursor::Boundary>,
    fork: Option<&super::chat_fork::ForkHistory>,
) -> Result<(Vec<TurnRow>, bool), StoreError> {
    let welcome =
        crate::store::legacy_welcome::turn_id(connection, chat.as_str())?.unwrap_or_default();
    let base = "SELECT t.id,t.project_id,t.chat_id,t.session_id,s.ordinal,
                t.runtime_epoch,t.ordinal,t.state,t.revision,
                t.created_at,t.updated_at,t.terminal_at,NULL,t.delivery_state='correlated',
                cp.turn_id IS NOT NULL
         FROM turns t JOIN agent_sessions s ON s.id=t.session_id
         LEFT JOIN acp_turn_checkpoints cp ON cp.turn_id=t.id AND cp.session_id=t.session_id
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id<>?3 AND
           NOT EXISTS(SELECT 1 FROM session_facts undone WHERE undone.session_id=t.session_id
             AND undone.turn_id=t.id AND undone.kind='turnUndone'
             AND (?7 IS NULL OR undone.session_id<>?8 OR undone.sequence<=?7))
           AND (?7 IS NULL OR s.ordinal<?9 OR (s.ordinal=?9 AND t.ordinal<=?10))";
    let before = cursor.map_or(String::new(), |boundary| {
        let through = if boundary.includes_boundary_turn() {
            "<="
        } else {
            "<"
        };
        format!("AND (s.ordinal,t.ordinal,t.id){through}(?4,?5,?6)")
    });
    let sql = format!("{base} {before} ORDER BY s.ordinal DESC,t.ordinal DESC,t.id DESC LIMIT 21");
    let mut result: Vec<TurnRow> = connection.cached_rows(
        &sql,
        params![
            project.as_str(),
            chat.as_str(),
            welcome,
            cursor.map(|boundary| boundary.session_ordinal),
            cursor.map(|boundary| boundary.turn_ordinal),
            cursor.map(|boundary| &boundary.turn_id),
            fork.map(|f| f.sequence),
            fork.map(|f| f.session.as_str()),
            fork.map(|f| f.session_ordinal),
            fork.map(|f| f.through_ordinal)
        ],
    )?;
    let more = result.len() > LIMITS.durable.history_page_turns as usize;
    if more {
        result.pop();
    }
    if let Some(boundary) = cursor.filter(|boundary| boundary.includes_boundary_turn()) {
        let first = result
            .first_mut()
            .filter(|row| row.id == boundary.turn_id)
            .ok_or(StoreError::Conflict("pageCursor"))?;
        first.item_before = boundary.item_before;
    }
    Ok((result, more))
}
