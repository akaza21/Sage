use rusqlite::{Transaction, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

/// Deterministic SplitMix64 PRNG (zero external dependencies).
pub(super) struct SplitMix64(u64);

impl SplitMix64 {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub(super) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn next_pct(&mut self) -> u8 {
        (self.next_u64() % 100) as u8
    }
}

/// Generates skewed synthetic item payloads:
/// - 80% small (~350 B compressible text)
/// - 15% medium (~6 KiB compressible code/logs)
/// - 3% large compressible (~24 KiB Markdown/code)
/// - 2% large incompressible (~16 KiB high-entropy media-like hex payload)
pub(super) fn synthetic_payload(
    root_idx: usize,
    turn_ord: usize,
    rng: &mut SplitMix64,
) -> (String, bool) {
    let roll = rng.next_pct();
    let (text, compressible) = if roll < 80 {
        let s = format!(
            "Root {root_idx} turn {turn_ord}: implemented incremental paging and verified \
             SQLite WAL checkpoint behavior across active and archived summaries. \
             Status: ok, revision={}.",
            rng.next_u64() % 10_000
        );
        (s, true)
    } else if roll < 95 {
        let mut buf = String::with_capacity(6_144);
        for line in 0..80 {
            buf.push_str(&format!(
                "fn step_{line}(root: usize) -> usize {{ root.wrapping_add({root_idx}) }}\n"
            ));
        }
        (buf, true)
    } else if roll < 98 {
        let mut buf = String::with_capacity(24_576);
        for sec in 0..240 {
            buf.push_str(&format!(
                "## Section {sec} (root {root_idx})\n- Verified keyset index scan and bounded page budgets.\n"
            ));
        }
        (buf, true)
    } else {
        let mut buf = String::with_capacity(16_384);
        buf.push_str("media:sha256:");
        for _ in 0..1024 {
            buf.push_str(&format!("{:016x}", rng.next_u64()));
        }
        (buf, false)
    };
    let json = serde_json::json!({
        "kind": "text",
        "payload": {
            "text": text,
        }
    })
    .to_string();
    (json, compressible)
}

pub(super) fn seed_child_snapshot(
    tx: &Transaction<'_>,
    pid: &str,
    chat_id: &str,
    sess_id: &str,
    root_idx: usize,
    ts: i64,
) -> AppResult<()> {
    let child_id = format!("child-snap-{root_idx:06}");
    let parent_ext = format!("ext-{sess_id}");
    tx.prepare_cached(
        "INSERT INTO acp_child_thread_owners
         (native_child_thread_id, project_id, chat_id, session_id, runtime_epoch, parent_thread_id, source, created_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, 'codexSubAgentActivity', ?6)",
    )
    .db()?
    .execute(params![child_id, pid, chat_id, sess_id, parent_ext, ts])
    .db()?;
    let stub = serde_json::json!({
        "childThreadId": child_id,
        "parentThreadId": parent_ext,
        "turns": [],
        "retentionLimited": false,
    })
    .to_string();
    tx.prepare_cached(
        "INSERT INTO acp_child_thread_transcripts
         (native_child_thread_id, project_id, chat_id, session_id, runtime_epoch, parent_thread_id,
          snapshot_json, snapshot_bytes, updated_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8)",
    )
    .db()?
    .execute(params![
        child_id,
        pid,
        chat_id,
        sess_id,
        parent_ext,
        stub,
        stub.len() as i64,
        ts,
    ])
    .db()?;
    Ok(())
}
