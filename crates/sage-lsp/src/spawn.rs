use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sage_process::process_tree::ProcessTree;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::error::{LspError, Result};

pub(crate) struct ContainedProcess {
    child: Child,
    tree: Option<ProcessTree>,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    pid: Option<u32>,
}

impl ContainedProcess {
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub(crate) fn take_stdio(&mut self) -> Option<(ChildStdin, ChildStdout, Option<ChildStderr>)> {
        let stdin = self.stdin.take()?;
        let stdout = self.stdout.take()?;
        let stderr = self.stderr.take();
        Some((stdin, stdout, stderr))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tree.as_ref().is_none_or(ProcessTree::is_empty)
    }

    pub(crate) async fn terminate_and_reap(&mut self, grace: Duration) {
        drop(self.stdin.take());
        if let Some(tree) = &self.tree {
            #[cfg(unix)]
            tree.end_on_request(grace).await;
            #[cfg(not(unix))]
            {
                let _ = tokio::time::timeout(grace, self.child.wait()).await;
            }
            tree.terminate();
        }
        if self.child.id().is_some() {
            let _ = self.child.start_kill();
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        if let Some(tree) = self.tree.take() {
            tree.mark_root_reaped();
            tree.close();
        }
    }
}

impl Drop for ContainedProcess {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(tree) = self.tree.take() {
            tree.terminate();
            tree.close();
        }
        let _ = self.child.start_kill();
    }
}

pub(crate) fn spawn_stdio_server(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(OsString, OsString)],
) -> Result<ContainedProcess> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = sage_process::spawn::spawn_suspended_tokio(&mut cmd).map_err(|err| {
        LspError::Containment {
            detail: format!("failed to spawn {}: {err}", program.display()),
        }
    })?;
    let tree = match ProcessTree::contain(&child) {
        Ok(tree) => tree,
        Err(err) => {
            let _ = child.start_kill();
            return Err(LspError::Containment {
                detail: format!("failed to contain {}: {err}", program.display()),
            });
        }
    };
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if stdin.is_none() || stdout.is_none() {
        tree.terminate();
        let _ = child.start_kill();
        tree.close();
        return Err(LspError::Containment {
            detail: "missing stdio pipe on spawned child".to_owned(),
        });
    }
    Ok(ContainedProcess {
        child,
        tree: Some(tree),
        stdin,
        stdout,
        stderr,
        pid,
    })
}

pub(crate) struct ContainedOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr: String,
}

pub(crate) async fn run_contained_command(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(OsString, OsString)],
    timeout_dur: Duration,
    (max_stdout, max_stderr): (usize, usize),
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<ContainedOutput> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(LspError::Cancelled);
    }
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = sage_process::spawn::spawn_suspended_tokio(&mut cmd).map_err(|err| {
        LspError::Containment {
            detail: format!("failed to spawn {}: {err}", program.display()),
        }
    })?;
    let tree = match ProcessTree::contain(&child) {
        Ok(tree) => tree,
        Err(err) => {
            let _ = child.start_kill();
            return Err(LspError::Containment {
                detail: format!("failed to contain {}: {err}", program.display()),
            });
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let run = async {
        tokio::join!(
            read_capped(stdout, max_stdout),
            read_capped(stderr, max_stderr),
            child.wait()
        )
    };

    let cancel_fut = async {
        if let Some(flag) = cancel {
            while !flag.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        } else {
            std::future::pending::<()>().await;
        }
    };

    let outcome = tokio::select! {
        biased;
        () = cancel_fut => {
            terminate_child(&mut child, &tree).await;
            return Err(LspError::Cancelled);
        }
        res = tokio::time::timeout(timeout_dur, run) => res,
    };

    let Ok(((out, out_trunc), (err, _), status)) = outcome else {
        terminate_child(&mut child, &tree).await;
        return Err(LspError::Timeout {
            secs: timeout_dur.as_secs(),
        });
    };

    if child.id().is_none() {
        tree.mark_root_reaped();
    }
    tree.close();
    let status = status?;
    Ok(ContainedOutput {
        success: status.success(),
        stdout: out,
        stdout_truncated: out_trunc,
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

async fn terminate_child(child: &mut Child, tree: &ProcessTree) {
    if child.id().is_none() {
        tree.mark_root_reaped();
    }
    tree.terminate();
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    tree.mark_root_reaped();
}

async fn read_capped(reader: Option<impl AsyncRead + Unpin>, cap: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::with_capacity(cap.min(16 * 1024));
    let mut truncated = false;
    let mut chunk = vec![0u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => return (kept, truncated),
            Ok(read) => {
                let room = cap.saturating_sub(kept.len());
                if read > room {
                    truncated = true;
                }
                kept.extend_from_slice(&chunk[..read.min(room)]);
            }
        }
    }
}
