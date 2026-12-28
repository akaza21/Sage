//! Runs the `tailscale` command with a cleared environment, a time limit and capped output.

use std::process::Stdio;
use std::time::Duration;

use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_tokio;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::tailscale_discovery::MAX_TAILSCALE_JSON_BYTES;
use crate::{TailscaleCliError, TransportError};

const TAILSCALE_KILL_GRACE: Duration = Duration::from_millis(500);

const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "SystemRoot",
    "WINDIR",
    "HOME",
    "USERPROFILE",
    "XDG_RUNTIME_DIR",
    "TMPDIR",
    "TEMP",
    "TMP",
];

fn tailscale_program_name() -> &'static str {
    if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    }
}

pub fn classify_tailscale_stderr(stderr: &str) -> TailscaleCliError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("logged out")
        || lower.contains("needslogin")
    {
        TailscaleCliError::NotLoggedIn
    } else if lower.contains("not running")
        || lower.contains("failed to connect to local tailscaled")
        || lower.contains("daemon")
        || lower.contains("stopped")
    {
        TailscaleCliError::NotRunning
    } else if lower.contains("permission denied") || lower.contains("access denied") {
        TailscaleCliError::PermissionDenied
    } else if lower.contains("unsupported") || lower.contains("not available") {
        TailscaleCliError::UnsupportedTarget
    } else {
        TailscaleCliError::Unknown
    }
}

pub(crate) async fn run_tailscale(
    args: &[&str],
    limit: Duration,
) -> Result<Vec<u8>, TransportError> {
    let mut cmd = Command::new(tailscale_program_name());
    cmd.args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ALLOWED_ENV_VARS {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }

    let mut child = spawn_suspended_tokio(&mut cmd).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            TransportError::Tailscale {
                kind: TailscaleCliError::NotInstalled,
            }
        } else {
            TransportError::Io(err)
        }
    })?;
    let tree = ProcessTree::contain(&child)?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task =
        tokio::spawn(async move { read_capped_pipe(stdout_pipe, MAX_TAILSCALE_JSON_BYTES).await });
    let stderr_task = tokio::spawn(async move { read_capped_pipe(stderr_pipe, 16_384).await });

    let status = match tokio::time::timeout(limit, child.wait()).await {
        Ok(res) => {
            tree.mark_root_reaped();
            res?
        }
        Err(_) => {
            #[cfg(unix)]
            tree.end_on_request(TAILSCALE_KILL_GRACE).await;
            #[cfg(not(unix))]
            {
                let _ = child.start_kill();
                tokio::time::sleep(TAILSCALE_KILL_GRACE.min(Duration::from_millis(100))).await;
                let _ = tree.terminate();
            }
            let _ = child.wait().await;
            tree.mark_root_reaped();
            return Err(TransportError::Timeout);
        }
    };

    let stdout_bytes = stdout_task.await.unwrap_or_else(|_| Ok(Some(Vec::new())))?;
    let stderr_bytes = stderr_task
        .await
        .unwrap_or_else(|_| Ok(Some(Vec::new())))?
        .unwrap_or_default();

    let Some(output) = stdout_bytes else {
        return Err(TransportError::CapacityExceeded {
            max: MAX_TAILSCALE_JSON_BYTES,
        });
    };
    if !status.success() {
        let stderr_str = String::from_utf8_lossy(&stderr_bytes);
        return Err(TransportError::Tailscale {
            kind: classify_tailscale_stderr(&stderr_str),
        });
    }
    Ok(output)
}

async fn read_capped_pipe<R: AsyncReadExt + Unpin>(
    pipe: Option<R>,
    limit: usize,
) -> Result<Option<Vec<u8>>, TransportError> {
    let Some(mut reader) = pipe else {
        return Ok(Some(Vec::new()));
    };
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            return Ok(Some(buf));
        }
        if buf.len() + n > limit {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}
