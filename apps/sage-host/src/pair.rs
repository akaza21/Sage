//! Pairing code generation and token hash verification.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use sage_core::sync::lock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const PAIRING_TTL_MILLIS: i64 = 10 * 60 * 1000;
const MAX_PAIRED_CLIENTS: usize = 32;
const MAX_PAIRING_ATTEMPTS: u32 = 5;

static PAIRED_STORE_LOCK: LazyLock<Mutex<HashMap<(PathBuf, String), u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClientEntry {
    pub label: String,
    pub token_sha256: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairingCode {
    pub code: String,
    pub expires_at_ms: i64,
}

impl PendingPairingCode {
    pub fn can_pair(&self, devices: &[PairedClientEntry]) -> bool {
        let made_at = self.expires_at_ms - PAIRING_TTL_MILLIS;
        let is_used = devices.iter().any(|device| device.created_at_ms > made_at);
        !is_used && self.expires_at_ms > sage_core::time::now_millis()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClientsFile {
    #[serde(default)]
    pub pending: Vec<PendingPairingCode>,
    #[serde(default)]
    pub clients: Vec<PairedClientEntry>,
}

pub fn create_pairing_code(profile_dir: &Path) -> Result<PendingPairingCode, PairError> {
    let mut attempts = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    fs::create_dir_all(profile_dir)?;
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    let now = sage_core::time::now_millis();
    file_data.pending.retain(|p| p.expires_at_ms > now);
    let dir_key = canonical_dir_key(profile_dir);
    prune_attempt_keys(&mut attempts, &dir_key, &file_data.pending);
    let raw = uuid::Uuid::new_v4().simple().to_string();
    let code = raw[..8].to_ascii_uppercase();
    let entry = PendingPairingCode {
        code: code.clone(),
        expires_at_ms: now + PAIRING_TTL_MILLIS,
    };
    if file_data.pending.len() >= 8 {
        let evicted = file_data.pending.remove(0);
        attempts.remove(&(dir_key.clone(), evicted.code));
    }
    attempts.remove(&(dir_key, code));
    file_data.pending.push(entry.clone());
    save_paired_file(&path, &file_data)?;
    Ok(entry)
}

/// Ends every code that has not been used yet.
pub fn discard_pairing_codes(profile_dir: &Path) -> Result<(), PairError> {
    let _guard = lock(&PAIRED_STORE_LOCK);
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    if file_data.pending.is_empty() {
        return Ok(());
    }
    file_data.pending.clear();
    save_paired_file(&path, &file_data)
}

pub fn approve_pairing_code(
    profile_dir: &Path,
    code: &str,
    label: &str,
    issued_token: &str,
) -> Result<bool, PairError> {
    let mut attempts = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    let now = sage_core::time::now_millis();
    file_data.pending.retain(|p| p.expires_at_ms > now);
    let dir_key = canonical_dir_key(profile_dir);
    prune_attempt_keys(&mut attempts, &dir_key, &file_data.pending);
    let upper = code.trim().to_ascii_uppercase();
    let matched_pos = file_data
        .pending
        .iter()
        .position(|p| constant_time_eq(p.code.as_bytes(), upper.as_bytes()));
    let Some(pos) = matched_pos else {
        if file_data.pending.is_empty() {
            return Ok(false);
        }
        let mut invalidated = false;
        file_data.pending.retain(|p| {
            let key = (dir_key.clone(), p.code.clone());
            let count = attempts.entry(key.clone()).or_insert(0);
            *count = count.saturating_add(1);
            if *count >= MAX_PAIRING_ATTEMPTS {
                attempts.remove(&key);
                invalidated = true;
                false
            } else {
                true
            }
        });
        if invalidated {
            save_paired_file(&path, &file_data)?;
        }
        return Ok(false);
    };
    let removed = file_data.pending.remove(pos);
    attempts.remove(&(dir_key, removed.code));
    while file_data.clients.len() >= MAX_PAIRED_CLIENTS {
        file_data.clients.remove(0);
    }
    file_data.clients.push(PairedClientEntry {
        label: label.trim().chars().take(64).collect(),
        token_sha256: sha256_hex(issued_token.as_bytes()),
        created_at_ms: now,
    });
    save_paired_file(&path, &file_data)?;
    Ok(true)
}

pub fn verify_paired_token(profile_dir: &Path, token: &str) -> bool {
    let _guard = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let path = paired_clients_path(profile_dir);
    let Ok(file_data) = load_paired_file(&path) else {
        tracing::warn!(?path, "refusing auth: paired-clients.json failed to parse");
        return false;
    };
    let candidate = sha256_hex(token.as_bytes());
    file_data
        .clients
        .iter()
        .any(|c| constant_time_eq(c.token_sha256.as_bytes(), candidate.as_bytes()))
}

pub fn paired_devices(profile_dir: &Path) -> Result<Vec<PairedClientEntry>, PairError> {
    let _guard = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Ok(load_paired_file(&paired_clients_path(profile_dir))?.clients)
}

pub fn forget_paired_device(profile_dir: &Path, token_sha256: &str) -> Result<(), PairError> {
    let _guard = PAIRED_STORE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let path = paired_clients_path(profile_dir);
    let mut file_data = load_paired_file(&path)?;
    file_data
        .clients
        .retain(|client| client.token_sha256 != token_sha256);
    save_paired_file(&path, &file_data)
}

fn paired_clients_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("paired-clients.json")
}

fn canonical_dir_key(profile_dir: &Path) -> PathBuf {
    fs::canonicalize(profile_dir).unwrap_or_else(|_| profile_dir.to_path_buf())
}

fn prune_attempt_keys(
    attempts: &mut HashMap<(PathBuf, String), u32>,
    dir_key: &Path,
    pending: &[PendingPairingCode],
) {
    attempts
        .retain(|(dir, code), _| dir != dir_key || pending.iter().any(|entry| entry.code == *code));
}

fn load_paired_file(path: &Path) -> Result<PairedClientsFile, PairError> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(PairedClientsFile::default()),
        Err(err) => Err(PairError::Io(err)),
    }
}

fn save_paired_file(path: &Path, data: &PairedClientsFile) -> Result<(), PairError> {
    let json = serde_json::to_vec_pretty(data)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        "paired-clients.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&json)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(PairError::Io(err));
    }
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
