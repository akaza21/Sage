//! Rolling file logging, panic hook, and startup error dialog for the GPUI desktop binary.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
const LOG_KEEP_FILES: usize = 3;
const PANIC_LOG_MAX_BYTES: u64 = 512 * 1024;

struct RollingLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RollingLog {
    fn open(path: PathBuf) -> Self {
        let _ = path.parent().map(fs::create_dir_all);
        let written = fs::metadata(&path).map_or(0, |m| m.len());
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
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
                let _ = fs::rename(&from, rotated(&self.path, idx));
            }
            self.written = 0;
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)
                .ok();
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

pub(crate) fn install_logging_and_panic_hook(logs_dir: &Path) {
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
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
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

fn append_panic_log(path: &Path, entry: &str) {
    let _ = path.parent().map(fs::create_dir_all);
    if fs::metadata(path).is_ok_and(|m| m.len() >= PANIC_LOG_MAX_BYTES) {
        let _ = fs::rename(path, rotated(path, 1));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(entry.as_bytes());
    }
}

pub(crate) fn report_startup_failure(logs_dir: &Path, detail: &str) {
    let path = logs_dir.join("sage-panic.log");
    tracing::error!(error = %detail, "Sage failed to start");
    append_panic_log(
        &path,
        &format!(
            "=== STARTUP FAILURE ts_ms={} ===\n{detail}\n",
            sage_core::time::now_millis()
        ),
    );
    let msg = format!(
        "Sage could not open its backend profile.\n\n{detail}\n\nDetails were logged to:\n{}",
        path.display()
    );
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
