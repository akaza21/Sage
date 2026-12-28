//! Rolling file logging, panic hook, and startup error dialog for the GPUI desktop binary.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
const LOG_KEEP_FILES: usize = 3;
const PANIC_LOG_MAX_BYTES: u64 = 512 * 1024;

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| is_symlink_or_reparse(&meta))
}

fn open_log_file(path: &Path, truncate: bool) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if is_symlink_path(path) {
        let _ = io::stderr().write_all(b"Sage warning: refusing symlinked log file.\n");
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "log file must not be a symbolic link",
        ));
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true);
    if truncate {
        opts.truncate(true);
    } else {
        opts.append(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "log path must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

/// Redacts secrets (Bearer/Authorization headers, URL userinfo, API keys, and
/// `SAGE_*_TOKEN=` values) from panic/startup payloads while preserving diagnostic text.
pub fn redact_panic_payload(payload: &str) -> String {
    sage_acp_core::sanitize_diagnostic_text(payload)
}

struct RollingLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RollingLog {
    fn open(path: PathBuf) -> Self {
        let file = open_log_file(&path, false).ok();
        let written = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        Self {
            path,
            file,
            written,
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if self.written.saturating_add(buf.len() as u64) > LOG_MAX_BYTES {
            self.file = None;
            for idx in (1..LOG_KEEP_FILES).rev() {
                let from = if idx == 1 {
                    self.path.clone()
                } else {
                    rotated(&self.path, idx - 1)
                };
                let to = rotated(&self.path, idx);
                if !is_symlink_path(&from) && !is_symlink_path(&to) {
                    let _ = fs::rename(&from, &to);
                }
            }
            self.written = 0;
            self.file = open_log_file(&self.path, true).ok();
        }
        if let Some(f) = self.file.as_mut()
            && f.write_all(buf).is_ok()
        {
            self.written = self.written.saturating_add(buf.len() as u64);
        }
    }
}

fn rotated(base: &Path, idx: usize) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!(".{idx}"));
    PathBuf::from(name)
}

#[derive(Clone)]
struct TeeLogMaker(Arc<Mutex<RollingLog>>);
struct TeeLogGuard<'a>(&'a Mutex<RollingLog>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeLogMaker {
    type Writer = TeeLogGuard<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        TeeLogGuard(&self.0)
    }
}

impl Write for TeeLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Ok(mut log) = self.0.lock() {
            log.write_bytes(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        Ok(())
    }
}

pub fn install_logging_and_panic_hook(logs_dir: &Path) {
    let maker = TeeLogMaker(Arc::new(Mutex::new(RollingLog::open(
        logs_dir.join("sage-gpui.log"),
    ))));
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(maker)
        .try_init();
    let panic_path = logs_dir.join("sage-panic.log");
    std::panic::set_hook(Box::new(move |info| {
        let raw_payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        let payload = redact_panic_payload(raw_payload);
        let loc = info.location().map_or_else(
            || "<unknown>".to_owned(),
            |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
        );
        let thr = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let entry = format!(
            "=== PANIC ts_ms={} thread={thr} location={loc} ===\n{payload}\nBacktrace:\n{}\n",
            sage_core::time::now_millis(),
            std::backtrace::Backtrace::force_capture()
        );
        append_panic_log(&panic_path, &entry);
        let _ = io::stderr().write_all(entry.as_bytes());
    }));
}

pub fn append_panic_log(path: &Path, entry: &str) -> bool {
    if is_symlink_path(path) {
        let _ = io::stderr().write_all(b"Sage warning: refusing symlinked log file.\n");
        return false;
    }
    let rotated_path = rotated(path, 1);
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() >= PANIC_LOG_MAX_BYTES)
        && !is_symlink_path(&rotated_path)
    {
        let _ = fs::rename(path, &rotated_path);
    }
    open_log_file(path, false).is_ok_and(|mut file| file.write_all(entry.as_bytes()).is_ok())
}

pub fn report_startup_failure(logs_dir: &Path, problem: &str, detail: &str) {
    let path = logs_dir.join("sage-panic.log");
    let redacted = redact_panic_payload(detail);
    tracing::error!(error = %redacted, "Sage failed to start");
    let is_logged = append_panic_log(
        &path,
        &format!(
            "=== STARTUP FAILURE ts_ms={} ===\n{redacted}\n",
            sage_core::time::now_millis()
        ),
    );
    let log = if is_logged {
        format!("\n\nDetails were logged to:\n{}", path.display())
    } else {
        String::new()
    };
    show_startup_error(&format!("{problem}\n\n{detail}{log}\n"));
}

pub fn show_startup_error(msg: &str) {
    let _ = io::stderr().write_all(msg.as_bytes());
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::PCWSTR;
        let title: Vec<u16> = "Sage Startup Error\0".encode_utf16().collect();
        let body: Vec<u16> = format!("{msg}\0").encode_utf16().collect();
        // SAFETY: `body` and `title` are NUL-terminated UTF-16 buffers kept alive for the call.
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(body.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
