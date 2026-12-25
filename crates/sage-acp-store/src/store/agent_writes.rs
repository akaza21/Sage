//! The agent's latest write to each file, so a file rewind can tell whether a
//! file still holds it. One row per session and file, replaced on each write,
//! recorded only for sessions whose file rewinds read it.
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sage_acp_protocol::intent::SafeResourceRef;
use sage_core::limits::LIMITS;
use sage_db::database::Database;
use sha2::{Digest, Sha256};

use super::{AdapterStoreOwner, StoreError};

/// Distinct files recorded per session. A file first written past it goes
/// unrecorded, so a rewind over it cannot verify it and keeps it.
const FILES_PER_SESSION: i64 = 4_096;
/// Recording stops once the session's facts reach this share of their limit,
/// the reserve activity rows keep too.
pub const HEADROOM_PERCENT: u64 = 90;
const BYTE_ORDER_MARK: char = '\u{feff}';

/// A file by root id and relative path.
pub type FileKey = (String, String);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentWrites {
    /// What the file may hold if nobody changed it since the agent's last
    /// write; empty when that is unknown.
    pub expected: Vec<[u8; 32]>,
    pub between_turns: BetweenTurns,
}

/// Whether each turn found the file as the agent's turn before it left it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BetweenTurns {
    #[default]
    Untouched,
    Changed,
    Unknown,
}

/// Records the Turn's write as the file's latest. Out of room, a new file goes
/// unrecorded and a known one is marked unread, so it reads as unverified
/// rather than changed; the batch still applies.
pub fn record(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    resource: &SafeResourceRef,
    digest: Option<&[u8; 32]>,
    now_millis: i64,
) -> Result<bool, StoreError> {
    let session = owner.session_id.as_str();
    let (root, path) = (resource.root_id.as_str(), resource.relative_path.as_str());
    let used: i64 = transaction.query_row(
        "SELECT fact_count FROM acp_session_usage WHERE session_id=?1",
        [session],
        |row| row.get(0),
    )?;
    let reserved = used >= (LIMITS.durable.facts_per_session * HEADROOM_PERCENT / 100) as i64;
    let known: bool = transaction
        .query_row(
            "SELECT 1 FROM acp_agent_file_writes
             WHERE session_id=?1 AND root_id=?2 AND relative_path=?3",
            params![session, root, path],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if reserved && !known {
        return Ok(false);
    }
    // In the reserve the row is only updated, never added, and its bytes unread.
    let digest = digest.filter(|_| !reserved);
    // A new file only: the count runs over the session's primary-key prefix.
    if !known {
        let files: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM acp_agent_file_writes WHERE session_id=?1",
            [session],
            |row| row.get(0),
        )?;
        if files >= FILES_PER_SESSION {
            return Ok(false);
        }
    }
    let changed = transaction.execute(
        "INSERT INTO acp_agent_file_writes(session_id,root_id,relative_path,turn_id,digest,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(session_id,root_id,relative_path) DO UPDATE SET
           turn_id=excluded.turn_id, digest=excluded.digest, updated_at=excluded.updated_at
         WHERE turn_id IS NOT excluded.turn_id OR digest IS NOT excluded.digest",
        params![
            session,
            root,
            path,
            owner.turn_id.as_str(),
            digest.map(|digest| digest.as_slice()),
            now_millis
        ],
    )?;
    Ok(changed == 1)
}

/// What the agent wrote to `files` in the turns an undo of `undone` removes.
/// A stored text may be only the passage that changed, so going back from the
/// newest one it counts as the whole file while each text meets the next.
pub fn agent_writes(
    database: &Database,
    session: &str,
    undone: &str,
    files: &HashSet<FileKey>,
) -> Result<HashMap<FileKey, AgentWrites>, StoreError> {
    let connection = database.connection();
    let mut recorded = recorded(&connection, session)?;
    recorded.retain(|file, _| files.contains(file));
    let mut writes: HashMap<FileKey, AgentWrites> = HashMap::new();
    let mut found_later: HashMap<FileKey, TurnDigest> = HashMap::new();
    for change in changes_since(&connection, session, undone)? {
        if !files.contains(&change.file) {
            continue;
        }
        let (found, written) = change.texts(&connection)?.unzip();
        let entry = writes.entry(change.file.clone()).or_default();
        let whole = if let Some((turn, later)) = found_later.get(&change.file) {
            let written = written.as_deref().map(text_digest);
            let meets = later.is_some() && written == *later;
            if !meets && *turn != change.turn && entry.between_turns == BetweenTurns::Untouched {
                entry.between_turns = match later.and(written) {
                    Some(_) => BetweenTurns::Changed,
                    None => BetweenTurns::Unknown,
                };
            }
            meets
        } else {
            let left = written.as_deref().map(on_disk).unwrap_or_default();
            let (turn, expected) = recorded.remove(&change.file).map_or_else(
                || (change.turn.clone(), left.clone()),
                |(turn, digest)| (turn, digest.into_iter().collect()),
            );
            let whole = expected.iter().any(|digest| left.contains(digest));
            if !whole && turn != change.turn {
                entry.between_turns = BetweenTurns::Unknown;
            }
            entry.expected = expected;
            whole
        };
        let found = found.filter(|_| whole).as_deref().map(text_digest);
        found_later.insert(change.file, (change.turn, found));
    }
    for (file, (_, digest)) in recorded {
        writes.entry(file).or_default().expected = digest.into_iter().collect();
    }
    Ok(writes)
}

type TurnDigest = (String, Option<[u8; 32]>);

struct Change {
    turn: String,
    file: FileKey,
    item: String,
    snapshot: Option<i64>,
}

impl Change {
    fn texts(&self, connection: &Connection) -> Result<Option<(String, String)>, StoreError> {
        let Some(snapshot) = self.snapshot else {
            return Ok(None);
        };
        let (found, written) = connection.query_row(
            "SELECT old_blob, new_blob FROM acp_file_change_snapshots
             WHERE item_id=?1 AND snapshot_revision=?2",
            params![self.item, snapshot],
            |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )?;
        Ok(String::from_utf8(found)
            .ok()
            .zip(String::from_utf8(written).ok()))
    }
}

fn changes_since(
    connection: &Connection,
    session: &str,
    undone: &str,
) -> Result<Vec<Change>, StoreError> {
    let mut statement = connection.prepare(concat!(
        "SELECT * FROM (
           SELECT t.ordinal AS turn_ordinal, i.ordinal AS item_ordinal, t.id, i.id,
             json_extract(i.payload_json,'$.payload.resource.resource.rootId') AS root,
             json_extract(i.payload_json,'$.payload.resource.resource.relativePath'),
             (SELECT MAX(s.snapshot_revision) FROM acp_file_change_snapshots s
              WHERE s.item_id=i.id) AS snapshot,
             json_extract(i.payload_json,'$.payload.truncated') AS truncated
           FROM turns t JOIN items i ON i.session_id=t.session_id AND i.turn_id=t.id
           WHERE t.session_id=?1 AND i.kind='fileChangeDiff' AND i.lifecycle='completed'
             AND json_extract(i.payload_json,'$.payload.byCommand') IS NULL
             AND t.ordinal >= (SELECT ordinal FROM turns WHERE session_id=?1 AND id=?2)
             AND ",
        super::turn_undo::visible_turn!("t.session_id", "t.id"),
        ") WHERE root IS NOT NULL AND (snapshot IS NOT NULL OR truncated)
         ORDER BY turn_ordinal DESC, item_ordinal DESC"
    ))?;
    let rows = statement.query_map([session, undone], |row| {
        Ok(Change {
            turn: row.get(2)?,
            item: row.get(3)?,
            file: (row.get(4)?, row.get(5)?),
            snapshot: row.get(6)?,
        })
    })?;
    rows.collect::<Result<_, _>>().map_err(StoreError::from)
}

fn recorded(
    connection: &Connection,
    session: &str,
) -> Result<HashMap<FileKey, TurnDigest>, StoreError> {
    let mut statement = connection.prepare(concat!(
        "SELECT w.root_id, w.relative_path, w.digest, w.turn_id FROM acp_agent_file_writes w
         WHERE w.session_id=?1 AND ",
        super::turn_undo::visible_turn!("w.session_id", "w.turn_id"),
        " LIMIT ?2"
    ))?;
    let rows = statement.query_map(params![session, FILES_PER_SESSION], |row| {
        Ok((
            (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
            row.get::<_, Option<Vec<u8>>>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (file, digest, turn) = row?;
        let digest = digest
            .map(|digest| <[u8; 32]>::try_from(digest.as_slice()))
            .transpose()
            .map_err(|_| StoreError::Corrupt("agent write digest"))?;
        Ok((file, (turn, digest)))
    })
    .collect()
}

fn plain(text: &str) -> String {
    text.trim_start_matches(BYTE_ORDER_MARK)
        .replace("\r\n", "\n")
}

fn text_digest(text: &str) -> [u8; 32] {
    Sha256::digest(plain(text)).into()
}

/// The harness reports text without its byte order mark and with plain line
/// ends, so the file may hold any of these.
fn on_disk(text: &str) -> Vec<[u8; 32]> {
    let unix = plain(text);
    let windows = unix.replace('\n', "\r\n");
    [unix, windows]
        .iter()
        .flat_map(|text| {
            [
                Sha256::digest(text).into(),
                Sha256::digest(format!("{BYTE_ORDER_MARK}{text}")).into(),
            ]
        })
        .collect()
}
