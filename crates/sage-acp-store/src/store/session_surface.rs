//! Durable session-scoped state: one bounded row per agent session holding
//! the harness title, the newest notices, and the live epoch's model and
//! activity rows. Updates rewrite the row in place, so storage never grows
//! with the number of events.

use rusqlite::{OptionalExtension, Transaction, params};
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::{EntityRevision, ProjectionRevision, RequiredText},
    intent::{
        ExternalId,
        session_event::{
            SESSION_ACTIVITIES_MAX, SessionNotice, SessionScopedEvent, SessionSurface,
            SessionSurfaceView, SurfaceChange,
        },
    },
};

use super::{AdapterStoreOwner, StoreError, facts};

/// Upper bound of one serialized surface; the schema enforces the same cap.
pub(super) const SURFACE_BYTES_MAX: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEventCommand {
    pub event: SessionScopedEvent,
    pub now_millis: i64,
}

/// Folds one session-scoped event into the owner session's row. The caller
/// has already verified that the owner is the session's live runtime epoch.
pub(super) fn apply_in(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    command: &SessionEventCommand,
) -> Result<bool, StoreError> {
    let (project, chat, session) = (
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
    );
    let projection = facts::next_projection_revision(transaction, project, chat)?;
    // The Turn's own record of an activity outlives this live surface.
    let recorded = match &command.event {
        SessionScopedEvent::Activity(row) => super::turn_activity_facts::record(
            transaction,
            owner,
            row,
            projection,
            command.now_millis,
        )?,
        _ => false,
    };
    let session_owner = [project, chat, session];
    fold_in(
        transaction,
        session_owner,
        owner.runtime_epoch.get(),
        projection,
        command,
        recorded,
    )
}

/// Folds a notice no Turn owns into the session's row: the caller has
/// verified that `runtime_epoch` is the session's live one.
pub(super) fn notice_in(
    transaction: &Transaction<'_>,
    [project, chat, session]: [&str; 3],
    runtime_epoch: u64,
    command: &SessionEventCommand,
) -> Result<Option<ProjectionRevision>, StoreError> {
    if !matches!(command.event, SessionScopedEvent::Notice(_)) {
        return Err(StoreError::BatchShape);
    }
    let projection = facts::next_projection_revision(transaction, project, chat)?;
    let applied = fold_in(
        transaction,
        [project, chat, session],
        runtime_epoch,
        projection,
        command,
        false,
    )?;
    Ok(applied.then_some(projection))
}

fn fold_in(
    transaction: &Transaction<'_>,
    [project, chat, session]: [&str; 3],
    runtime_epoch: u64,
    projection: ProjectionRevision,
    command: &SessionEventCommand,
    recorded: bool,
) -> Result<bool, StoreError> {
    let stored = read(transaction, project, chat, session)?;
    let revision = stored.as_ref().map(|(_, revision)| *revision);
    let mut surface = stored.map(|(surface, _)| surface).unwrap_or_default();
    let mut event = command.event.clone();
    if let SessionScopedEvent::Notice(notice) = &mut event
        && notice.identity.is_none()
    {
        // An exact replay reuses the record, without treating its copy as a
        // semantic problem identity. New unclassified events stay distinct.
        let existing = surface.notices.iter().find(|stored| {
            stored.level == notice.level
                && stored.diagnostic == notice.diagnostic
                && stored.text == notice.text
                && stored.source == notice.source
        });
        notice.identity = match existing {
            Some(stored) => stored.identity.clone(),
            None => Some(
                RequiredText::new(
                    "noticeIdentity",
                    format!("session-notice:{session}:{}", projection.get()),
                )
                .map_err(|_| StoreError::Corrupt("notice identity"))?,
            ),
        };
    }
    let change = match surface.apply(runtime_epoch, &event) {
        Some(change) => change,
        None if recorded => {
            facts::publish_send_neutral_projection(
                transaction,
                project,
                chat,
                session,
                projection,
                command.now_millis,
            )?;
            return Ok(true);
        }
        None => return Ok(false),
    };
    match &command.event {
        SessionScopedEvent::Title { title: Some(title) } => {
            crate::chat_title::apply_harness_title_in(
                transaction,
                project,
                chat,
                title.as_str(),
                command.now_millis,
            )?
        }
        SessionScopedEvent::Title { title: None } => crate::chat_title::clear_harness_title_in(
            transaction,
            project,
            chat,
            command.now_millis,
        )?,
        _ => {}
    }
    let json = bounded_json(&mut surface)?;
    let next = match revision {
        Some(revision) => revision.next().map_err(|_| StoreError::CounterExhausted)?,
        None => EntityRevision::ZERO,
    };
    transaction.execute(
        "INSERT INTO acp_session_surfaces
           (session_id,project_id,chat_id,surface_json,revision,updated_at)
         VALUES (?3,?1,?2,?4,?5,?6)
         ON CONFLICT(session_id) DO UPDATE SET
           surface_json=excluded.surface_json,revision=excluded.revision,
           updated_at=excluded.updated_at",
        params![
            project,
            chat,
            session,
            json,
            next.get() as i64,
            command.now_millis
        ],
    )?;
    let publish = match change {
        SurfaceChange::SendNeutral => facts::publish_send_neutral_projection,
        SurfaceChange::SendRelevant => facts::publish_projection,
    };
    publish(
        transaction,
        project,
        chat,
        session,
        projection,
        command.now_millis,
    )?;
    Ok(true)
}

/// Serializes the surface within the row cap. Each field is byte-capped,
/// but JSON escaping can still push a full surface over it, so the oldest
/// display rows give way instead of the whole adapter batch failing.
fn bounded_json(surface: &mut SessionSurface) -> Result<String, StoreError> {
    loop {
        let json = serde_json::to_string(surface)
            .map_err(|_| StoreError::Corrupt("session surface serialization"))?;
        if json.len() <= SURFACE_BYTES_MAX {
            return Ok(json);
        }
        if !surface.evict_oldest() {
            return Err(StoreError::PayloadTooLarge);
        }
    }
}

pub fn view(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    runtime_epoch: Option<u64>,
) -> Result<Option<SessionSurfaceView>, StoreError> {
    Ok(read(&database.connection(), project, chat, session)?
        .map(|(surface, _)| surface.view(runtime_epoch)))
}

/// Composes the active session's live surface view together with retained
/// background tasks from earlier sessions in the same chat so Overview and `+`
/// keep background task visibility across harness switches.
pub fn chat_view(
    database: &Database,
    project: &str,
    chat: &str,
    current_session: &str,
    runtime_epoch: Option<u64>,
) -> Result<Option<SessionSurfaceView>, StoreError> {
    let connection = database.connection();
    let mut base = read(&connection, project, chat, current_session)?
        .map(|(surface, _)| surface.view(runtime_epoch));
    let mut statement = connection.prepare(
        "SELECT session_id, surface_json FROM acp_session_surfaces
         WHERE project_id=?1 AND chat_id=?2 AND session_id!=?3
         ORDER BY updated_at DESC, session_id DESC
         LIMIT 32",
    )?;
    let rows = statement
        .query_map(params![project, chat, current_session], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (session_id, json) in rows {
        let Ok(surface) = serde_json::from_str::<SessionSurface>(&json) else {
            continue;
        };
        if !surface.is_bounded() {
            continue;
        }
        let archived = surface.historical_background_tasks();
        if archived.is_empty() {
            continue;
        }
        let target = base.get_or_insert_with(SessionSurfaceView::default);
        for mut activity in archived {
            if target.activities.len() >= SESSION_ACTIVITIES_MAX {
                break;
            }
            // Namespace historical keys by session so two harnesses with the
            // same task id never collide in the merged list.
            activity.key = format!("{session_id}:{}", activity.key);
            if !target
                .activities
                .iter()
                .any(|existing| existing.key == activity.key)
            {
                target.activities.push(activity);
            }
        }
        if target.activities.len() >= SESSION_ACTIVITIES_MAX {
            break;
        }
    }
    Ok(base)
}

const SILENT_CHILD_MILLIS: i64 = 60 * 60 * 1_000;

/// Whether the session's live runtime still runs background work: a
/// background task, a running subagent that can still be stopped, as
/// Resources lists them, or a child still in a turn and heard from lately. The rail status and the idle sweep both ask this.
pub fn runs_background_work(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
) -> Result<bool, StoreError> {
    runs_background_work_in(&database.connection(), project, chat, session)
}

pub(super) fn runs_background_work_in(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: &str,
) -> Result<bool, StoreError> {
    let epoch: Option<i64> = connection.query_row(
        "SELECT MAX(runtime_epoch) FROM session_runtime_epochs
         WHERE session_id=?1 AND state IN ('starting','running','terminating')",
        params![session],
        |row| row.get(0),
    )?;
    let Some(epoch) = epoch.and_then(|epoch| u64::try_from(epoch).ok()) else {
        return Ok(false);
    };
    let runs_child: bool = connection
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM acp_child_thread_states s
               JOIN acp_child_thread_owners o USING(native_child_thread_id)
               LEFT JOIN acp_child_thread_transcripts t USING(native_child_thread_id)
               WHERE s.project_id=?1 AND s.chat_id=?2 AND s.session_id=?3 AND s.runtime_epoch=?4
                 AND s.state='running' AND COALESCE(t.updated_at,o.created_at)>?5)",
        )?
        .query_row(
            params![
                project,
                chat,
                session,
                epoch as i64,
                sage_core::time::now_millis() - SILENT_CHILD_MILLIS
            ],
            |row| row.get(0),
        )?;
    if runs_child {
        return Ok(true);
    }
    Ok(read(connection, project, chat, session)?
        .map(|(surface, _)| surface.view(Some(epoch)))
        .is_some_and(|view| {
            view.activities.iter().any(|activity| {
                !activity.state.is_terminal()
                    && (activity.kind.as_str() == "backgroundTask"
                        || (activity.kind.as_str() == "subagent" && activity.stoppable))
            })
        }))
}

/// The harness id of a live activity, named by its view key.
pub fn activity_id(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    key: &str,
) -> Result<Option<ExternalId>, StoreError> {
    Ok(read(&database.connection(), project, chat, session)?
        .and_then(|(surface, _)| surface.activity_id(key).cloned()))
}

pub fn is_undoable_turn(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<bool, StoreError> {
    let latest: Option<(String, String, Option<i64>)> = connection
        .query_row(
            concat!(
                "SELECT t.id,t.session_id,t.terminal_at FROM turns t
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND ",
                super::turn_undo::visible_turn!("t.session_id", "t.id"),
                " ORDER BY t.created_at DESC, t.ordinal DESC LIMIT 1"
            ),
            params![project, chat],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(latest
        .is_some_and(|(id, owner, terminal)| id == turn && owner == session && terminal.is_some()))
}

pub(crate) fn read(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: &str,
) -> Result<Option<(SessionSurface, EntityRevision)>, StoreError> {
    let Some((json, revision)) = connection
        .query_row(
            "SELECT surface_json,revision FROM acp_session_surfaces
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3",
            params![project, chat, session],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut surface = serde_json::from_str::<SessionSurface>(&json)
        .ok()
        .filter(SessionSurface::is_bounded)
        .ok_or(StoreError::Corrupt("session surface"))?;
    let revision = u64::try_from(revision)
        .ok()
        .and_then(|revision| EntityRevision::new(revision).ok())
        .ok_or(StoreError::Corrupt("session surface revision"))?;
    // Historical records have no problem metadata. Give each its own stable
    // record identity; the next write persists these before the list can move.
    for (index, notice) in surface.notices.iter_mut().enumerate() {
        if notice.identity.is_none() {
            notice.identity = Some(
                RequiredText::new(
                    "noticeIdentity",
                    format!("legacy-notice:{session}:{}:{index}", revision.get()),
                )
                .map_err(|_| StoreError::Corrupt("notice identity"))?,
            );
        }
    }
    Ok(Some((surface, revision)))
}

pub(super) fn notices(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: Option<&str>,
) -> Result<Vec<SessionNotice>, StoreError> {
    let Some(session) = session else {
        return Ok(Vec::new());
    };
    Ok(read(connection, project, chat, session)?
        .map(|(surface, _)| surface.notices)
        .unwrap_or_default())
}
