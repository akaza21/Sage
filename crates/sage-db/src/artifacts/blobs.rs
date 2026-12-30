//! Tier 3 content-addressed binary media blob storage beside `artifacts.db`.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use rusqlite::{Connection, params};
use sage_core::artifacts::{
    ArtifactMediaManifest, ArtifactMediaSource, MAX_ARTIFACT_BLOB_BYTES,
    MAX_ARTIFACT_BLOB_CHUNK_BYTES, is_allowed_media_blob_ext, is_valid_sha256_hex,
    mime_for_media_ext,
};
use sage_core::error::{AppError, AppResult};
use sage_core::files::{read_file_chunk_no_follow, reject_path_alias};

use super::schema::ensure_directory_no_alias;
use crate::query::Query;

pub const MAX_IN_MEMORY_BLOBS: usize = 64;
pub const MAX_IN_MEMORY_BLOB_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobReadChunk {
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub mime: String,
    pub eof: bool,
}

fn validate_key(sha256: &str, ext: &str) -> AppResult<String> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if !is_valid_sha256_hex(sha256) || !is_allowed_media_blob_ext(&ext) {
        return Err(AppError::InvalidRequest(
            "invalid blob sha256 or extension".into(),
        ));
    }
    Ok(ext)
}

pub(super) fn store_media_blob(
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    bytes: &[u8],
    ext_hint: Option<&str>,
) -> AppResult<ArtifactMediaManifest> {
    let (_, manifest) = sage_images::probe_media_blob(bytes, ext_hint)?;
    let name = format!(
        "{}.{}",
        manifest.sha256.as_deref().unwrap_or_default(),
        manifest.ext.as_deref().unwrap_or_default()
    );
    if let Some(root) = files_root {
        let dir = root.join("blobs");
        ensure_directory_no_alias(root)?;
        ensure_directory_no_alias(&dir)?;
        let target = dir.join(&name);
        reject_path_alias(&target)?;
        if fs::symlink_metadata(&target).is_ok_and(|m| m.is_file() && m.len() == manifest.bytes) {
            return Ok(manifest);
        }
        let tmp = dir.join(format!(".tmp.{name}.{}", std::process::id()));
        reject_path_alias(&tmp)?;
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        reject_path_alias(&target)?;
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            if !fs::symlink_metadata(&target)
                .is_ok_and(|m| m.is_file() && m.len() == manifest.bytes)
            {
                return Err(err.into());
            }
        }
    } else {
        let mut map = in_memory
            .lock()
            .map_err(|_| AppError::InvalidRequest("blob lock poisoned".into()))?;
        if !map.contains_key(&name) {
            let total: usize = map.values().map(Vec::len).sum();
            if map.len() >= MAX_IN_MEMORY_BLOBS
                || total.saturating_add(bytes.len()) > MAX_IN_MEMORY_BLOB_BYTES
            {
                return Err(AppError::ResourceLimit(
                    "in-memory media blob store capacity reached".into(),
                ));
            }
            map.insert(name, bytes.to_vec());
        }
    }
    Ok(manifest)
}

fn manifest_blob_key(content: &str) -> Option<(String, String)> {
    let m = ArtifactMediaManifest::parse(content)?;
    if m.source != ArtifactMediaSource::Blob {
        return None;
    }
    Some((m.sha256?, m.ext?))
}

pub(super) fn collect_chat_blob_keys(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Vec<(String, String)>> {
    let contents: Vec<String> = connection.rows(
        "SELECT DISTINCT content FROM artifact_versions
         WHERE project_id = ?1 AND chat_id = ?2 AND content LIKE '%\"sageMedia\"%'",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for content in contents {
        if let Some(key) = manifest_blob_key(&content)
            && seen.insert(key.clone())
        {
            out.push(key);
        }
    }
    Ok(out)
}

pub(super) fn prune_unreferenced_blobs(
    connection: &Connection,
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    candidates: &[(String, String)],
) -> AppResult<()> {
    for (sha256, ext) in candidates {
        let Ok(clean_ext) = validate_key(sha256, ext) else {
            continue;
        };
        let pattern = format!("%\"{sha256}\"%");
        let remaining: Vec<String> = connection.rows(
            "SELECT content FROM artifact_versions WHERE content LIKE ?1",
            params![pattern],
            |row| row.get(0),
        )?;
        let still_used = remaining
            .iter()
            .filter_map(|c| manifest_blob_key(c))
            .any(|(s, e)| s == *sha256 && e == clean_ext);
        if still_used {
            continue;
        }
        let name = format!("{sha256}.{clean_ext}");
        if let Some(root) = files_root {
            let dir = root.join("blobs");
            let target = dir.join(&name);
            if reject_path_alias(root).is_ok()
                && reject_path_alias(&dir).is_ok()
                && reject_path_alias(&target).is_ok()
            {
                let _ = fs::remove_file(&target);
            }
        } else if let Ok(mut map) = in_memory.lock() {
            map.remove(&name);
        }
    }
    Ok(())
}

pub(super) fn read_media_blob(
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    sha256: &str,
    ext: &str,
    offset: u64,
    max_bytes: usize,
) -> AppResult<BlobReadChunk> {
    let ext = validate_key(sha256, ext)?;
    let mime = mime_for_media_ext(&ext)
        .unwrap_or("application/octet-stream")
        .to_owned();
    let cap = max_bytes.clamp(1, MAX_ARTIFACT_BLOB_CHUNK_BYTES);
    let name = format!("{sha256}.{ext}");
    let Some(root) = files_root else {
        let map = in_memory
            .lock()
            .map_err(|_| AppError::InvalidRequest("blob lock poisoned".into()))?;
        let all = map
            .get(&name)
            .ok_or_else(|| AppError::InvalidRequest("media blob not found".into()))?;
        let start = usize::try_from(offset).unwrap_or(all.len()).min(all.len());
        let end = start.saturating_add(cap).min(all.len());
        return Ok(BlobReadChunk {
            bytes: all[start..end].to_vec(),
            total_bytes: all.len() as u64,
            mime,
            eof: end >= all.len(),
        });
    };
    let dir = root.join("blobs");
    reject_path_alias(root)?;
    reject_path_alias(&dir)?;
    let (bytes, total_bytes, eof) = read_file_chunk_no_follow(
        &dir.join(&name),
        offset,
        cap,
        MAX_ARTIFACT_BLOB_BYTES as u64,
    )?;
    Ok(BlobReadChunk {
        bytes,
        total_bytes,
        mime,
        eof,
    })
}

pub(super) fn resolve_media_blob_path(
    files_root: Option<&Path>,
    sha256: &str,
    ext: &str,
) -> AppResult<Option<PathBuf>> {
    let ext = validate_key(sha256, ext)?;
    let Some(root) = files_root else {
        return Ok(None);
    };
    let (dir, target) = (
        root.join("blobs"),
        root.join("blobs").join(format!("{sha256}.{ext}")),
    );
    reject_path_alias(root)?;
    reject_path_alias(&dir)?;
    reject_path_alias(&target)?;
    Ok(target.is_file().then_some(target))
}
