use rusqlite::{Transaction, params};
use sage_core::error::AppResult;
use sage_db::{database::Database, error::SqliteResultExt};

use super::payloads::{SplitMix64, seed_child_snapshot, synthetic_payload};
use super::{ScaleFixtureReport, ScaleFixtureSpec};

const BASE_TIME_MS: i64 = 1_760_000_000_000;
const BINDING_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CAPABILITIES_JSON: &str = r#"{"schemaVersion":1,"protocolVersion":"fixture-v1","newSession":true,"resumeSession":true,"loadSession":true,"closeSession":true,"prompt":true,"cancel":true,"nativeSessionFork":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;

struct SeedCounters {
    project_chats: Vec<i64>,
    project_sessions: Vec<i64>,
    project_turns: Vec<i64>,
    project_items: Vec<i64>,
    project_bytes: Vec<i64>,
    next_tab_pos: Vec<i64>,
    report: ScaleFixtureReport,
}

pub(super) fn seed_into_database(
    database: &Database,
    spec: ScaleFixtureSpec,
) -> AppResult<ScaleFixtureReport> {
    let project_count = spec.project_count();
    let batch_size = spec.batch_size.clamp(1, 512);
    let mut rng = SplitMix64::new(spec.seed);
    let mut counters = SeedCounters {
        project_chats: vec![0; project_count],
        project_sessions: vec![0; project_count],
        project_turns: vec![0; project_count],
        project_items: vec![0; project_count],
        project_bytes: vec![0; project_count],
        next_tab_pos: vec![0; project_count],
        report: ScaleFixtureReport {
            seed: spec.seed,
            root_count: spec.root_count,
            project_count,
            total_chats: 0,
            active_roots: 0,
            archived_roots: 0,
            side_chats: 0,
            fork_chats: 0,
            delegated_chats: 0,
            sessions: 0,
            turns: 0,
            items: 0,
            child_transcripts: 0,
            logical_item_bytes: 0,
            compressible_item_bytes: 0,
            incompressible_item_bytes: 0,
            physical_db_bytes: 0,
            wal_bytes: 0,
            seed_ms: 0,
        },
    };

    database.change(|tx| -> AppResult<()> {
        for p in 0..project_count {
            let pid = project_id(p);
            let pname = format!("Project {p:02}");
            crate::insert_project_row(tx, &pid, &pname, BASE_TIME_MS)?;
            crate::seed_empty_project(tx, &pid, None, BASE_TIME_MS)?;
            tx.execute(
                "INSERT INTO project_roots(id, project_id, absolute_path, canonical_key, ordinal)
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![
                    format!("root-{p:02}"),
                    pid,
                    format!("/synthetic/project-{p:02}"),
                    format!("/synthetic/project-{p:02}"),
                ],
            )
            .db()?;
        }
        Ok(())
    })?;

    let mut root_idx = 0_usize;
    while root_idx < spec.root_count {
        let end = (root_idx + batch_size).min(spec.root_count);
        database.change(|tx| -> AppResult<()> {
            for r in root_idx..end {
                seed_one_root(tx, &spec, r, &mut rng, &mut counters)?;
            }
            Ok(())
        })?;
        root_idx = end;
    }

    database.change(|tx| -> AppResult<()> {
        let (mut tc, mut ts, mut tt, mut ti, mut tb) = (0_i64, 0_i64, 0_i64, 0_i64, 0_i64);
        for p in 0..project_count {
            tc += counters.project_chats[p];
            ts += counters.project_sessions[p];
            tt += counters.project_turns[p];
            ti += counters.project_items[p];
            tb += counters.project_bytes[p];
            tx.execute(
                "UPDATE acp_project_usage
                 SET chat_count=?2, session_count=?3, turn_count=?4,
                     item_count=?5, payload_bytes=?6, revision=revision+1
                 WHERE project_id=?1",
                params![
                    project_id(p),
                    counters.project_chats[p],
                    counters.project_sessions[p],
                    counters.project_turns[p],
                    counters.project_items[p],
                    counters.project_bytes[p],
                ],
            )
            .db()?;
        }
        tx.execute(
            "UPDATE acp_store_usage
             SET chat_count=?1, session_count=?2, turn_count=?3,
                 item_count=?4, item_bytes=?5, shared_payload_bytes=?5, revision=revision+1
             WHERE singleton=1",
            params![tc, ts, tt, ti, tb],
        )
        .db()?;
        Ok(())
    })?;

    Ok(counters.report)
}

fn seed_one_root(
    tx: &Transaction<'_>,
    spec: &ScaleFixtureSpec,
    root_idx: usize,
    rng: &mut SplitMix64,
    counters: &mut SeedCounters,
) -> AppResult<()> {
    let p = root_idx % spec.project_count();
    let pid = project_id(p);
    let archived = (root_idx * 100) / spec.root_count.max(1) < usize::from(spec.archived_pct);
    let ts = if root_idx.is_multiple_of(10) {
        BASE_TIME_MS + ((root_idx / 10) as i64) * 10_000
    } else {
        BASE_TIME_MS + (root_idx as i64) * 1_000 + (rng.next_u64() % 500) as i64
    };
    let root_id = format!("chat-{:08x}-{root_idx:06}", spec.seed as u32);
    let title = format!(
        "Thread {root_idx:06} ({})",
        if archived { "archived" } else { "active" }
    );
    let pinned = !archived && root_idx.is_multiple_of(37);

    insert_chat(
        tx, p, &pid, &root_id, &title, "{}", !archived, pinned, ts, counters,
    )?;
    if archived {
        counters.report.archived_roots += 1;
    } else {
        counters.report.active_roots += 1;
    }

    let (sess_id, first_turn_id) =
        seed_session_and_turns(tx, spec, p, &pid, &root_id, root_idx, ts, rng, counters)?;
    if spec.include_child_snapshots && root_idx.is_multiple_of(20) {
        seed_child_snapshot(tx, &pid, &root_id, &sess_id, root_idx, ts)?;
        counters.report.child_transcripts += 1;
    }

    if !spec.include_families || archived {
        return Ok(());
    }
    let roll = rng.next_pct();
    if roll < 15 {
        let side_id = format!("side-chat-{:08x}-{root_idx:06}", spec.seed as u32);
        let meta = serde_json::json!({"parentChatId": root_id}).to_string();
        insert_chat(
            tx,
            p,
            &pid,
            &side_id,
            "Side thread",
            &meta,
            true,
            false,
            ts + 5,
            counters,
        )?;
        counters.report.side_chats += 1;
    } else if roll < 25 {
        let fork_id = format!("fork-{:08x}-{root_idx:06}", spec.seed as u32);
        insert_chat(
            tx,
            p,
            &pid,
            &fork_id,
            "Forked thread",
            "{}",
            true,
            false,
            ts + 7,
            counters,
        )?;
        tx.execute(
            "INSERT INTO chat_lineage
             (child_project_id, child_chat_id, parent_project_id, parent_chat_id,
              source_session_id, source_turn_id, relation, created_at)
             VALUES (?1, ?2, ?1, ?3, ?4, ?5, 'nativeFork', ?6)",
            params![pid, fork_id, root_id, sess_id, first_turn_id, ts + 7],
        )
        .db()?;
        counters.report.fork_chats += 1;
    } else if roll < 30 {
        let del_id = format!("del-{:08x}-{root_idx:06}", spec.seed as u32);
        insert_chat(
            tx,
            p,
            &pid,
            &del_id,
            "Delegated worker",
            "{}",
            true,
            false,
            ts + 9,
            counters,
        )?;
        tx.execute(
            "INSERT INTO delegated_subthreads
             (child_chat_id, project_id, parent_chat_id, root_chat_id, depth, role, lifecycle, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 1, 'worker', 'completed', ?4, ?4)",
            params![del_id, pid, root_id, ts + 9],
        )
        .db()?;
        counters.report.delegated_chats += 1;
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal deterministic chat row seeder"
)]
fn insert_chat(
    tx: &Transaction<'_>,
    proj_idx: usize,
    pid: &str,
    chat_id: &str,
    title: &str,
    metadata_json: &str,
    attached: bool,
    pinned: bool,
    ts: i64,
    counters: &mut SeedCounters,
) -> AppResult<()> {
    let ordinal = counters.project_chats[proj_idx];
    counters.project_chats[proj_idx] += 1;
    counters.report.total_chats += 1;
    tx.prepare_cached(
        "INSERT INTO chats
         (id, project_id, ordinal, title, projection_revision, created_at, updated_at, title_source)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5, 'user')",
    )
    .db()?
    .execute(params![chat_id, pid, ordinal, title, ts])
    .db()?;
    if attached {
        let pos = counters.next_tab_pos[proj_idx];
        counters.next_tab_pos[proj_idx] += 1;
        tx.prepare_cached(
            "INSERT INTO workbench_tabs
             (id, project_id, kind, title, position, pinned, dirty, status, metadata_json, created_at, updated_at)
             VALUES (?1, ?2, 'chat', ?3, ?4, ?5, 0, 'idle', ?6, ?7, ?7)",
        )
        .db()?
        .execute(params![chat_id, pid, title, pos, pinned, metadata_json, ts])
        .db()?;
        tx.prepare_cached(
            "INSERT INTO chat_tabs(project_id, chat_id, tab_id, attached_at)
             VALUES (?1, ?2, ?2, ?3)",
        )
        .db()?
        .execute(params![pid, chat_id, ts])
        .db()?;
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal deterministic session/turn seeder"
)]
fn seed_session_and_turns(
    tx: &Transaction<'_>,
    spec: &ScaleFixtureSpec,
    proj_idx: usize,
    pid: &str,
    chat_id: &str,
    root_idx: usize,
    ts: i64,
    rng: &mut SplitMix64,
    counters: &mut SeedCounters,
) -> AppResult<(String, String)> {
    let sess_id = format!("sess-{:08x}-{root_idx:06}", spec.seed as u32);
    let ext_sess = format!("ext-{sess_id}");
    tx.prepare_cached(
        "INSERT INTO agent_sessions
         (id, project_id, chat_id, ordinal, binding_id, binding_digest, external_session_id,
          capabilities_json, state, residency, created_at, updated_at, terminal_at)
         VALUES (?1, ?2, ?3, 0, 'codex-app-server', ?4, ?5, ?6, 'closed', 'cold', ?7, ?7, ?7)",
    )
    .db()?
    .execute(params![
        sess_id,
        pid,
        chat_id,
        BINDING_DIGEST,
        ext_sess,
        CAPABILITIES_JSON,
        ts,
    ])
    .db()?;
    tx.prepare_cached(
        "INSERT INTO session_runtime_epochs
         (project_id, chat_id, session_id, runtime_epoch, state, artifact_digest, started_at, terminal_at)
         VALUES (?1, ?2, ?3, 1, 'exited', ?4, ?5, ?5)",
    )
    .db()?
    .execute(params![pid, chat_id, sess_id, BINDING_DIGEST, ts])
    .db()?;

    let turns_per_chat = if spec.include_payloads { 2 } else { 1 };
    let (mut sess_items, mut sess_bytes) = (0_i64, 0_i64);
    let first_turn_id = format!("turn-{:08x}-{root_idx:06}-0", spec.seed as u32);

    for t_ord in 0..turns_per_chat {
        let turn_id = format!("turn-{:08x}-{root_idx:06}-{t_ord}", spec.seed as u32);
        let turn_ts = ts + t_ord as i64 * 100;
        tx.prepare_cached(
            "INSERT INTO turns
             (id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id,
              state, delivery_state, created_at, updated_at, terminal_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?1, 'completed', 'correlated', ?6, ?6, ?6)",
        )
        .db()?
        .execute(params![
            turn_id,
            pid,
            chat_id,
            sess_id,
            t_ord as i64,
            turn_ts
        ])
        .db()?;
        counters.report.turns += 1;
        counters.project_turns[proj_idx] += 1;

        if spec.include_payloads {
            let (payload, is_compressible) = synthetic_payload(root_idx, t_ord, rng);
            let bytes = payload.len() as i64;
            let digest = crate::hex_digest(payload.as_bytes());
            let item_id = format!("item-{:08x}-{root_idx:06}-{t_ord}", spec.seed as u32);
            tx.prepare_cached(
                "INSERT INTO items
                 (id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, origin,
                  kind, lifecycle, external_item_id, payload_json, payload_bytes, payload_digest,
                  created_at, updated_at, terminal_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, 'primary', 'text', 'completed', ?1,
                         ?6, ?7, ?8, ?9, ?9, ?9)",
            )
            .db()?
            .execute(params![
                item_id, pid, chat_id, sess_id, turn_id, payload, bytes, digest, turn_ts
            ])
            .db()?;
            sess_items += 1;
            sess_bytes += bytes;
            counters.report.items += 1;
            counters.report.logical_item_bytes += bytes as u64;
            if is_compressible {
                counters.report.compressible_item_bytes += bytes as u64;
            } else {
                counters.report.incompressible_item_bytes += bytes as u64;
            }
        }
    }

    tx.prepare_cached(
        "INSERT INTO acp_session_usage
         (project_id, chat_id, session_id, turn_count, item_count, item_bytes,
          fact_count, fact_bytes, payload_bytes, revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?6, 1)",
    )
    .db()?
    .execute(params![
        pid,
        chat_id,
        sess_id,
        turns_per_chat as i64,
        sess_items,
        sess_bytes,
    ])
    .db()?;

    counters.report.sessions += 1;
    counters.project_sessions[proj_idx] += 1;
    counters.project_items[proj_idx] += sess_items;
    counters.project_bytes[proj_idx] += sess_bytes;
    Ok((sess_id, first_turn_id))
}

fn project_id(index: usize) -> String {
    format!("proj-{index:02}")
}
