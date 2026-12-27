use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_core::sync::lock;
use tokio::io::AsyncReadExt as _;
use tokio::process::ChildStderr;
use tokio::task::JoinHandle;

use crate::error::{LspError, Result};
use crate::project_code::installed_toolchain;
use crate::spawn::run_contained_command;

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const LAST_WORDS_WAIT: Duration = Duration::from_millis(500);
const KEPT_BYTES: usize = 4096;
const REASON_LINES: usize = 5;
const REASON_CHARS: usize = 600;

#[derive(Clone, Default)]
pub(crate) struct PrintedErrors(Arc<Mutex<Vec<u8>>>);

impl PrintedErrors {
    pub(crate) fn follow(&self, mut pipe: ChildStderr) -> JoinHandle<()> {
        let kept = Arc::clone(&self.0);
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok(n) = pipe.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let printed = String::from_utf8_lossy(&buf[..n]);
                tracing::debug!(target: "sage_lsp::stderr", "{printed}");
                let mut kept = lock(&kept);
                kept.extend_from_slice(&buf[..n]);
                let extra = kept.len().saturating_sub(KEPT_BYTES);
                kept.drain(..extra);
            }
        })
    }

    pub(crate) async fn into_failure(
        self,
        program: &Path,
        reading: Option<&mut JoinHandle<()>>,
    ) -> LspError {
        if let Some(reading) = reading {
            let _ = tokio::time::timeout(LAST_WORDS_WAIT, reading).await;
        }
        stopped_early(program, &lock(&self.0))
    }
}

pub async fn check_program(program: &Path, project: &Path) -> Result<()> {
    let (args, away) = ([OsString::from("--version")], std::env::temp_dir());
    let env = installed_toolchain(project).await;
    let limits = (KEPT_BYTES, KEPT_BYTES);
    let run = run_contained_command(program, &args, &away, &env, VERSION_TIMEOUT, limits, None);
    match run.await {
        Ok(output) if !output.success => Err(stopped_early(program, output.stderr.as_bytes())),
        Ok(_) | Err(LspError::Timeout { .. }) => Ok(()),
        Err(err) => Err(err),
    }
}

fn stopped_early(program: &Path, printed: &[u8]) -> LspError {
    let server = program.file_stem().unwrap_or(program.as_os_str());
    LspError::StoppedEarly {
        server: server.to_string_lossy().into_owned(),
        reason: last_lines(printed),
    }
}

fn last_lines(printed: &[u8]) -> String {
    let text = String::from_utf8_lossy(printed);
    let is_filled = |line: &&str| !line.trim().is_empty();
    let lines: Vec<_> = text.lines().filter(is_filled).collect();
    if lines.is_empty() {
        return "it gave no reason".to_owned();
    }
    let last = lines[lines.len().saturating_sub(REASON_LINES)..].join("\n");
    let extra = last.chars().count().saturating_sub(REASON_CHARS);
    last.chars().skip(extra).collect()
}
