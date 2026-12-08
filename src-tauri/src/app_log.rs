use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EARLY_BUFFER_BYTES: usize = 64 * 1024;
const MAX_SURFACE_BYTES: usize = 128;
const MAX_TRIGGER_BYTES: usize = 64;
const LOG_FILE_NAME: &str = "sage.log";
const ROTATED_LOG_FILE_NAME: &str = "sage.log.1";

struct RollingLog {
    dir: Option<PathBuf>,
    file: Option<File>,
    written: u64,
    max_bytes: u64,
    early_buffer: Vec<u8>,
}

impl RollingLog {
    fn new(max_bytes: u64) -> Self {
        Self {
            dir: None,
            file: None,
            written: 0,
            max_bytes: max_bytes.max(1024),
            early_buffer: Vec::new(),
        }
    }

    fn attach_dir(&mut self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join(LOG_FILE_NAME);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        self.dir = Some(dir.to_path_buf());
        self.file = Some(file);
        self.written = written;
        if !self.early_buffer.is_empty() {
            let buffered = std::mem::take(&mut self.early_buffer);
            self.write_bytes(&buffered);
        }
        Ok(())
    }

    fn rotate(&mut self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
        let active = dir.join(LOG_FILE_NAME);
        let rotated = dir.join(ROTATED_LOG_FILE_NAME);
        let _ = fs::remove_file(&rotated);
        let _ = fs::rename(&active, &rotated);
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&active)
            .ok();
        self.written = 0;
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if self.dir.is_none() {
            let remaining = MAX_EARLY_BUFFER_BYTES.saturating_sub(self.early_buffer.len());
            let take = remaining.min(bytes.len());
            if take > 0 {
                self.early_buffer.extend_from_slice(&bytes[..take]);
            }
            return;
        }
        if self.written.saturating_add(bytes.len() as u64) > self.max_bytes {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut()
            && file.write_all(bytes).is_ok()
        {
            self.written = self.written.saturating_add(bytes.len() as u64);
        }
    }

    fn flush(&mut self) {
        if let Some(file) = self.file.as_mut() {
            let _ = file.flush();
        }
    }
}

static APP_LOG: OnceLock<Mutex<RollingLog>> = OnceLock::new();

fn global_log() -> &'static Mutex<RollingLog> {
    APP_LOG.get_or_init(|| Mutex::new(RollingLog::new(MAX_LOG_BYTES)))
}

pub(crate) struct AppLogWriter;

impl Write for AppLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Ok(mut guard) = global_log().lock() {
            guard.write_bytes(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut guard) = global_log().lock() {
            guard.flush();
        }
        Ok(())
    }
}

pub(crate) fn make_writer() -> AppLogWriter {
    AppLogWriter
}

pub(crate) fn attach_log_dir(dir: &Path) {
    if let Ok(mut guard) = global_log().lock() {
        let _ = guard.attach_dir(dir);
    }
}

fn validate_label(value: &str, max_bytes: usize, field: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > max_bytes || value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!("invalid loading trace {field}"));
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn record_loading_trace(
    surface: String,
    trigger: String,
    shown_at: u64,
    visible_ms: u64,
) -> Result<(), String> {
    validate_label(&surface, MAX_SURFACE_BYTES, "surface")?;
    validate_label(&trigger, MAX_TRIGGER_BYTES, "trigger")?;
    tracing::info!(
        target: "sage_loading_trace",
        surface = %surface,
        trigger = %trigger,
        shown_at,
        visible_ms,
        "loading_state"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_buffer_flushes_on_attach_and_respects_cap() {
        let dir = std::env::temp_dir().join(format!("sage-app-log-early-{}", uuid::Uuid::new_v4()));
        let mut log = RollingLog::new(4096);
        log.write_bytes(b"early-line\n");
        let oversized = vec![b'x'; MAX_EARLY_BUFFER_BYTES + 128];
        log.write_bytes(&oversized);
        assert_eq!(log.early_buffer.len(), MAX_EARLY_BUFFER_BYTES);

        log.attach_dir(&dir).expect("attach");
        log.flush();
        let active = fs::read(dir.join(LOG_FILE_NAME)).expect("read active log");
        assert!(active.starts_with(b"early-line\n"));
        assert_eq!(active.len(), MAX_EARLY_BUFFER_BYTES);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_when_exceeding_max_bytes() {
        let dir =
            std::env::temp_dir().join(format!("sage-app-log-rotate-{}", uuid::Uuid::new_v4()));
        let mut log = RollingLog::new(1024);
        log.attach_dir(&dir).expect("attach");
        let chunk = vec![b'a'; 700];
        log.write_bytes(&chunk);
        let second = vec![b'b'; 700];
        log.write_bytes(&second);
        log.flush();

        let rotated = fs::read(dir.join(ROTATED_LOG_FILE_NAME)).expect("read rotated");
        let active = fs::read(dir.join(LOG_FILE_NAME)).expect("read active");
        assert_eq!(rotated, chunk);
        assert_eq!(active, second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_loading_trace_labels() {
        assert!(record_loading_trace("LaunchScreen".into(), "boot".into(), 1000, 12).is_ok());
        assert!(record_loading_trace(String::new(), "boot".into(), 1000, 12).is_err());
        assert!(record_loading_trace("Bad\nSurface".into(), "boot".into(), 1000, 12).is_err());
        assert!(
            record_loading_trace(
                "LaunchScreen".into(),
                "a".repeat(MAX_TRIGGER_BYTES + 1),
                1,
                2
            )
            .is_err()
        );
    }
}
