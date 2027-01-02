//! Streaming, SHA-256 read-back verified pre-deletion archive export (#1431).
//!
//! Writes a bounded-memory NDJSON archive in 256-row pages, `sync_all()`s,
//! atomically renames into `output_dir`, re-reads the committed file to verify
//! exact byte count and SHA-256 digest, and writes a sibling JSON manifest.

use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult, refuse},
    files::reject_path_alias,
    time::now_millis,
};
use sage_db::{database::Database, query::Query};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    chat_rows::validate_chat_identifier,
    data_cleanup::{CleanupScope, scope_condition},
};

const EXPORT_PAGE: i64 = 256;
const READBACK_BUFFER: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedCleanupExport {
    pub archive_path: PathBuf,
    pub manifest_path: PathBuf,
    pub sha256_hex: String,
    pub bytes_written: u64,
    pub exported_chats: u64,
    pub exported_turns: u64,
    pub exported_items: u64,
    pub exported_artifacts: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportManifest {
    version: u32,
    project_id: String,
    scope: String,
    archive_file: String,
    sha256_hex: String,
    bytes_written: u64,
    exported_chats: u64,
    exported_turns: u64,
    exported_items: u64,
    exported_artifacts: u64,
    created_at_ms: i64,
}

/// Streams all chats matching `(project, scope)` to a verified NDJSON archive +
/// SHA-256 manifest in `output_dir`, re-reading the file from disk to confirm
/// byte-exact integrity before returning (#1431).
pub fn export_cleanup_scope_verified(
    database: &Database,
    project: &str,
    scope: CleanupScope,
    output_dir: &Path,
) -> AppResult<VerifiedCleanupExport> {
    validate_chat_identifier("Project ID", project)?;
    fs::create_dir_all(output_dir)?;
    reject_path_alias(output_dir)?;

    let created_at_ms = now_millis();
    let nonce = uuid::Uuid::new_v4();
    let stem = format!("sage-cleanup-export-{created_at_ms}-{nonce}");
    let archive_name = format!("{stem}.ndjson");
    let manifest_name = format!("{stem}.manifest.json");
    let archive_path = output_dir.join(&archive_name);
    let manifest_path = output_dir.join(&manifest_name);
    let archive_part = output_dir.join(format!(".{archive_name}.part"));
    let manifest_part = output_dir.join(format!(".{manifest_name}.part"));

    let write_result = stream_archive(database, project, scope, created_at_ms, &archive_part);
    let (
        sha256_hex,
        bytes_written,
        exported_chats,
        exported_turns,
        exported_items,
        exported_artifacts,
    ) = match write_result {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_file(&archive_part);
            return Err(err);
        }
    };

    fs::rename(&archive_part, &archive_path)?;

    // Independent read-back verification before acknowledging the export.
    let (readback_sha, readback_bytes) = hash_file(&archive_path)?;
    if readback_sha != sha256_hex || readback_bytes != bytes_written {
        let _ = fs::remove_file(&archive_path);
        return Err(AppError::InvalidRequest(
            "Export read-back SHA-256 verification failed".into(),
        ));
    }

    let manifest = ExportManifest {
        version: 1,
        project_id: project.to_owned(),
        scope: scope_label(scope),
        archive_file: archive_name,
        sha256_hex: sha256_hex.clone(),
        bytes_written,
        exported_chats,
        exported_turns,
        exported_items,
        exported_artifacts,
        created_at_ms,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
    {
        let mut file = File::create(&manifest_part)?;
        file.write_all(&manifest_bytes)?;
        file.sync_all()?;
    }
    fs::rename(&manifest_part, &manifest_path)?;

    Ok(VerifiedCleanupExport {
        archive_path,
        manifest_path,
        sha256_hex,
        bytes_written,
        exported_chats,
        exported_turns,
        exported_items,
        exported_artifacts,
    })
}

/// Verifies an existing cleanup archive on disk against its sibling manifest.
pub fn verify_cleanup_export(
    archive_path: &Path,
    manifest_path: &Path,
) -> AppResult<VerifiedCleanupExport> {
    reject_path_alias(archive_path)?;
    reject_path_alias(manifest_path)?;
    let raw = fs::read_to_string(manifest_path)?;
    let manifest: ExportManifest =
        serde_json::from_str(&raw).map_err(|err| AppError::InvalidRequest(err.to_string()))?;
    let (sha256_hex, bytes_written) = hash_file(archive_path)?;
    if sha256_hex != manifest.sha256_hex || bytes_written != manifest.bytes_written {
        return refuse("Cleanup export integrity check failed: SHA-256 or byte size mismatch");
    }
    Ok(VerifiedCleanupExport {
        archive_path: archive_path.to_path_buf(),
        manifest_path: manifest_path.to_path_buf(),
        sha256_hex,
        bytes_written,
        exported_chats: manifest.exported_chats,
        exported_turns: manifest.exported_turns,
        exported_items: manifest.exported_items,
        exported_artifacts: manifest.exported_artifacts,
    })
}

type StreamStats = (String, u64, u64, u64, u64, u64);

fn stream_archive(
    database: &Database,
    project: &str,
    scope: CleanupScope,
    created_at_ms: i64,
    archive_part: &Path,
) -> AppResult<StreamStats> {
    let file = File::create(archive_part)?;
    let mut writer = HashingWriter::new(BufWriter::new(file));

    writer.write_json_line(&serde_json::json!({
        "kind": "header",
        "version": 1,
        "projectId": project,
        "scope": scope_label(scope),
        "createdAtMs": created_at_ms,
    }))?;

    let connection = database.read_connection();
    let condition = scope_condition(scope);
    let page_sql = format!(
        "SELECT c.id, c.title, c.created_at, c.updated_at
         FROM chats c
         WHERE c.project_id = ?1 AND ({condition}) AND c.id > ?2
         ORDER BY c.id ASC
         LIMIT ?3"
    );

    let mut cursor = String::new();
    let mut exported_chats = 0u64;
    let mut exported_turns = 0u64;
    let mut exported_items = 0u64;
    let mut exported_artifacts = 0u64;

    loop {
        let chats: Vec<(String, String, i64, i64)> =
            connection.rows(&page_sql, params![project, cursor, EXPORT_PAGE], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
        if chats.is_empty() {
            break;
        }
        let fetched = chats.len();
        if let Some((last_id, ..)) = chats.last() {
            cursor.clone_from(last_id);
        }
        for (chat_id, title, created_at, updated_at) in chats {
            writer.write_json_line(&serde_json::json!({
                "kind": "chat",
                "projectId": project,
                "chatId": chat_id,
                "title": title,
                "createdAt": created_at,
                "updatedAt": updated_at,
            }))?;
            exported_chats = exported_chats.saturating_add(1);

            let turns: Vec<(String, String, i64, String, i64, Option<i64>)> = connection.rows(
                "SELECT id, session_id, ordinal, state, created_at, terminal_at
                 FROM turns WHERE project_id = ?1 AND chat_id = ?2
                 ORDER BY ordinal ASC, id ASC",
                params![project, chat_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )?;
            for (turn_id, session_id, ordinal, state, turn_created, terminal_at) in turns {
                writer.write_json_line(&serde_json::json!({
                    "kind": "turn",
                    "chatId": chat_id,
                    "sessionId": session_id,
                    "turnId": turn_id,
                    "ordinal": ordinal,
                    "state": state,
                    "createdAt": turn_created,
                    "terminalAt": terminal_at,
                }))?;
                exported_turns = exported_turns.saturating_add(1);
            }

            let items: Vec<(String, String, String, i64, String, String)> = connection.rows(
                "SELECT id, session_id, turn_id, ordinal, kind, payload_json
                 FROM items WHERE project_id = ?1 AND chat_id = ?2
                 ORDER BY rowid ASC",
                params![project, chat_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )?;
            for (item_id, session_id, turn_id, ordinal, kind, payload_json) in items {
                writer.write_json_line(&serde_json::json!({
                    "kind": "item",
                    "chatId": chat_id,
                    "sessionId": session_id,
                    "turnId": turn_id,
                    "itemId": item_id,
                    "ordinal": ordinal,
                    "itemKind": kind,
                    "payloadJson": payload_json,
                }))?;
                exported_items = exported_items.saturating_add(1);
            }

            if let Ok(artifacts) = database.artifacts().list_artifacts(project, &chat_id) {
                for artifact in artifacts {
                    writer.write_json_line(&serde_json::json!({
                        "kind": "artifactSummary",
                        "chatId": chat_id,
                        "artifact": artifact,
                    }))?;
                    exported_artifacts = exported_artifacts.saturating_add(1);
                }
            }
        }
        if (fetched as i64) < EXPORT_PAGE {
            break;
        }
    }

    let (sha256_hex, bytes_written) = writer.finish()?;
    Ok((
        sha256_hex,
        bytes_written,
        exported_chats,
        exported_turns,
        exported_items,
        exported_artifacts,
    ))
}

fn scope_label(scope: CleanupScope) -> String {
    match scope {
        CleanupScope::Archived => "archived".to_owned(),
        CleanupScope::Project => "project".to_owned(),
        CleanupScope::Stale(cutoff) => format!("stale:{cutoff}"),
    }
}

struct HashingWriter {
    inner: BufWriter<File>,
    hasher: Sha256,
    bytes: u64,
}

impl HashingWriter {
    fn new(inner: BufWriter<File>) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes: 0,
        }
    }

    fn write_bytes(&mut self, data: &[u8]) -> AppResult<()> {
        self.inner.write_all(data)?;
        self.hasher.update(data);
        self.bytes = self.bytes.saturating_add(data.len() as u64);
        Ok(())
    }

    fn write_json_line(&mut self, value: &serde_json::Value) -> AppResult<()> {
        let line =
            serde_json::to_vec(value).map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        self.write_bytes(&line)?;
        self.write_bytes(b"\n")
    }

    fn finish(mut self) -> AppResult<(String, u64)> {
        self.inner.flush()?;
        let file = self
            .inner
            .into_inner()
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        file.sync_all()?;
        let digest = self.hasher.finalize();
        Ok((hex_encode(&digest), self.bytes))
    }
}

fn hash_file(path: &Path) -> AppResult<(String, u64)> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; READBACK_BUFFER];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((hex_encode(&hasher.finalize()), total))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
