use std::{io::Read, ops::Deref, path::Path};

use rusqlite::{Connection, OpenFlags};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sha2::{Digest, Sha256};

use super::{
    invalid, limit,
    paths::{file_name, with_suffix},
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FileFingerprint {
    pub(super) present: bool,
    pub(super) bytes: u64,
    pub(super) sha256: Option<String>,
}

pub(super) struct AnchoredConnection {
    connection: Connection,
    _anchor: super::platform::SqlitePathAnchor,
}

impl Deref for AnchoredConnection {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

pub(super) fn file_fingerprint(path: &Path) -> AppResult<FileFingerprint> {
    let cap = artifact_cap(path)?;
    let mut file = match sage_core::files::open_read_no_follow(path) {
        Ok(file) => file,
        Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FileFingerprint {
                present: false,
                bytes: 0,
                sha256: None,
            });
        }
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() > cap {
        return limit("migration artifact exceeds its physical byte limit");
    }
    let mut hash = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0_u8; 1_048_576];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes = bytes.saturating_add(read as u64);
        if bytes > cap {
            return limit("migration artifact grew beyond its physical byte limit");
        }
        hash.update(&buffer[..read]);
    }
    Ok(FileFingerprint {
        present: true,
        bytes,
        sha256: Some(format!("{:x}", hash.finalize())),
    })
}

pub(super) fn open_read_only(path: &Path) -> AppResult<AnchoredConnection> {
    sage_core::files::reject_path_alias(path)?;
    require_read_only_wal_state(path)?;
    let anchor = super::platform::anchor_existing_sqlite(path, false)?;
    let uri = read_only_uri(path)?;
    let connection = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .db()?;
    connection.pragma_update(None, "query_only", true).db()?;
    anchor.verify_path(path)?;
    Ok(AnchoredConnection {
        connection,
        _anchor: anchor,
    })
}

fn read_only_uri(path: &Path) -> AppResult<String> {
    let text = path.to_str().ok_or_else(|| {
        AppError::InvalidRequest("SQLite migration path is not valid UTF-8".into())
    })?;
    let normalized = sqlite_uri_path(text);
    let mut encoded = String::with_capacity(normalized.len() + 32);
    for byte in normalized.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(&mut encoded, "%{byte:02X}").expect("writing to String cannot fail");
        }
    }
    if encoded.starts_with("//") {
        return Ok(format!("file://{encoded}?mode=ro&immutable=1"));
    }
    Ok(format!("file:{encoded}?mode=ro&immutable=1"))
}

#[cfg(windows)]
fn sqlite_uri_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}").replace('\\', "/")
    } else {
        path.strip_prefix(r"\\?\")
            .unwrap_or(path)
            .replace('\\', "/")
    }
}

#[cfg(not(windows))]
fn sqlite_uri_path(path: &str) -> String {
    path.into()
}

fn require_read_only_wal_state(path: &Path) -> AppResult<()> {
    let wal = with_suffix(path, "-wal")?;
    sage_core::files::reject_path_alias(&wal)?;
    sage_core::files::reject_path_alias(&with_suffix(path, "-shm")?)?;
    if std::fs::metadata(&wal).is_ok_and(|wal| wal.len() > 0) {
        return invalid(
            "nonempty WAL requires an offline checkpoint before immutable schema migration",
        );
    }
    Ok(())
}

fn artifact_cap(path: &Path) -> AppResult<u64> {
    let name = file_name(path)?;
    if matches!(
        name,
        "sage.v5.db.stage-journal"
            | "sage.pre-v5.db.stage-journal"
            | "sage.pre-v18.db.stage-journal"
    ) {
        Ok(super::limits::JOURNAL_BYTES)
    } else if name.ends_with("-wal") || name.contains("db-wal.retired") {
        Ok(super::limits::WAL_HARD_BYTES)
    } else if name.ends_with("-shm") || name.contains("db-shm.retired") {
        Ok(super::limits::SIDE_FILES_BYTES)
    } else if matches!(
        name,
        "sage.db"
            | "sage.pre-v5.db.stage"
            | "sage.pre-v5.db"
            | "sage.pre-v18.db.stage"
            | "sage.pre-v18.db"
            | "sage.v5.db.stage"
            | "sage.v4.db.retired"
            | "sage.migration-probe.db"
    ) {
        Ok(super::limits::LIVE_SQLITE_BYTES)
    } else {
        invalid("unrecognized migration artifact filename")
    }
}
