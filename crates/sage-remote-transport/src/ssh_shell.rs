//! One POSIX shell on the remote computer that runs every step of a connection, so that
//! `ssh` signs in once where it cannot share a connection (Windows).

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::route::{BootstrapStage, HostConnectError};
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_tokio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdout, Command};
use tokio::sync::Mutex;

use crate::TransportError;
use crate::askpass::AskpassBroker;
use crate::bootstrap::{RemoteBootstrapExecutor, RemoteExecFuture, RemoteShell};
use crate::sign_in::{SignInPrompts, within};
use crate::ssh_wire::{
    STDERR_DRAIN_BUDGET, SshStdioStream, StderrCapture, StdioProxyStream, refused_connection,
};

pub(crate) const SHELL_COMMAND: [&str; 2] = ["sh", "-s"];
pub(crate) const MAX_PROBE_OUTPUT_BYTES: usize = 512 * 1024;
const SSH_EXEC_TIMEOUT: Duration = Duration::from_secs(30);
const SSH_UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const READY: &str = "SAGE_READY";
const DONE: &str = "SAGE_DONE=";
const ANNOUNCE: &str = "printf '\\nSAGE_READY\\n'";

pub struct SshShell {
    line: Mutex<Option<SshStdioStream>>,
}

pub enum OpenedShell {
    Ready(Box<SshShell>),
    NotFound(String),
}

impl SshShell {
    pub async fn open(
        mut cmd: Command,
        askpass: Option<AskpassBroker>,
        notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
        prompts: Option<&Arc<SignInPrompts>>,
        limit: Duration,
    ) -> Result<OpenedShell, TransportError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let stdin = child.stdin.take().ok_or(TransportError::Closed)?;
        let stdout = child.stdout.take().ok_or(TransportError::Closed)?;
        let stderr = child.stderr.take().ok_or(TransportError::Closed)?;
        let errors = StderrCapture::spawn(stderr, notice_tx);
        let mut line = SshStdioStream {
            child,
            tree,
            stdin,
            stdout,
            askpass,
        };
        let opened = within(prompts, limit, async {
            line.say(&format!("{ANNOUNCE}\n")).await;
            match read_until(&mut line.stdout, READY).await {
                Ok(_) => Ok(None),
                Err(_) => line.child.wait().await.map(Some),
            }
        })
        .await??;
        let Some(status) = opened else {
            errors.stop_notices();
            let line = Mutex::new(Some(line));
            return Ok(OpenedShell::Ready(Box::new(Self { line })));
        };
        line.tree.mark_root_reaped();
        let errors = errors.finish(STDERR_DRAIN_BUDGET).await;
        let refused = refused_connection(status, &errors);
        if status.code() == Some(255) {
            return Err(refused.into());
        }
        Ok(OpenedShell::NotFound(refused.to_string()))
    }

    pub(crate) async fn run(
        &self,
        script: &str,
        payload: Option<&[u8]>,
    ) -> Result<String, TransportError> {
        let mut slot = self.line.lock().await;
        let mut line = slot.take().ok_or(TransportError::Closed)?;
        let step = match payload {
            None => format!("({script}\n) </dev/null 2>&1"),
            Some(bytes) => format!(
                "head -c {} | (({script}\n) 2>&1; code=$?; cat >/dev/null; exit $code)",
                bytes.len()
            ),
        };
        let step = format!("{{ {ANNOUNCE}; {step}; printf '\\n{DONE}%s\\n' \"$?\"; }}\n");
        let work = async {
            line.say(&step).await;
            read_until(&mut line.stdout, READY).await?;
            if let Some(bytes) = payload {
                let _ = line.stdin.write_all(bytes).await;
                let _ = line.stdin.flush().await;
            }
            read_until(&mut line.stdout, DONE).await
        };
        let done = tokio::time::timeout(step_limit(payload), work).await;
        let (answer, code) = done.map_err(|_| TransportError::Timeout)??;
        *slot = Some(line);
        checked_answer(code.parse().ok(), answer.clone(), answer)
    }

    pub async fn become_proxy(
        &self,
        command: &str,
    ) -> Result<Option<StdioProxyStream>, TransportError> {
        let Some(mut line) = self.line.lock().await.take() else {
            return Ok(None);
        };
        let start = async {
            line.say(&format!("{ANNOUNCE}; exec {command}\n")).await;
            read_until(&mut line.stdout, READY).await
        };
        let started = tokio::time::timeout(step_limit(None), start).await;
        started.map_err(|_| TransportError::Timeout)??;
        Ok(Some(line))
    }
}

impl RemoteBootstrapExecutor for SshShell {
    fn exec_script<'a>(
        &'a self,
        _shell: RemoteShell,
        script: &'a str,
    ) -> RemoteExecFuture<'a, String> {
        Box::pin(self.run(script, None))
    }

    fn upload_and_install<'a>(
        &'a self,
        _shell: RemoteShell,
        script: &'a str,
        payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        Box::pin(async move { self.run(script, Some(payload)).await.map(|_| ()) })
    }
}

impl SshStdioStream {
    async fn say(&mut self, words: &str) {
        let _ = self.stdin.write_all(words.as_bytes()).await;
        let _ = self.stdin.flush().await;
    }
}

/// Reads byte by byte, because what follows the mark may already belong to the helper.
async fn read_until(
    stdout: &mut ChildStdout,
    mark: &str,
) -> Result<(String, String), TransportError> {
    let mut said = Vec::new();
    let mut line_start = 0;
    while said.len() < MAX_PROBE_OUTPUT_BYTES {
        let byte = stdout.read_u8().await.map_err(|_| TransportError::Closed)?;
        if byte != b'\n' {
            said.push(byte);
            continue;
        }
        let line = String::from_utf8_lossy(&said[line_start..]);
        if let Some(rest) = line.trim().strip_prefix(mark) {
            let rest = rest.to_owned();
            said.truncate(line_start);
            return Ok((String::from_utf8_lossy(&said).into_owned(), rest));
        }
        said.push(byte);
        line_start = said.len();
    }
    Err(TransportError::Closed)
}

pub(crate) fn step_limit(payload: Option<&[u8]>) -> Duration {
    if payload.is_some() {
        SSH_UPLOAD_TIMEOUT
    } else {
        SSH_EXEC_TIMEOUT
    }
}

pub(crate) fn checked_answer(
    code: Option<i32>,
    answer: String,
    detail: String,
) -> Result<String, TransportError> {
    match code {
        Some(0) => Ok(answer),
        Some(42) => Err(HostConnectError::BinaryVerifyFailed.into()),
        _ => Err(code.and_then(HelperInTheWay::from_exit_code).map_or(
            TransportError::Bootstrap {
                stage: BootstrapStage::CheckingBinary,
                detail,
            },
            TransportError::from,
        )),
    }
}
