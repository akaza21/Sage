//! One disposable, contained title-generation process on Sage's existing
//! async runtime. Harness bindings supply the command, how the exchange is
//! framed on stdin, and how the bounded reply is read from stdout.
use crate::adapter::AdapterRuntimeError;
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    process::ChildStdout,
    sync::{Semaphore, oneshot},
};

pub(crate) mod platform;
use platform::{OwnedTree, Process, exit_code};

pub const TITLE_DEADLINE: Duration = Duration::from_secs(25);
pub const TITLE_EXIT_GRACE: Duration = Duration::from_millis(2_500);
pub const MAX_TITLE_INPUT_BYTES: usize = 4096;
const MAX_STDERR_DIAG_BYTES: usize = 1024;

pub type TitleStdout = DuplexStream;
pub type TitleReply = Pin<Box<dyn Future<Output = Option<String>> + Send + 'static>>;

/// Harness-specific framing of one title exchange.
pub struct TitleExchange {
    pub harness: &'static str,
    /// Retained until cleanup ends, including when the owning chat is dropped.
    pub capacity: &'static Semaphore,
    pub encode: fn(&str) -> Vec<u8>,
    /// EOF-delimited harnesses need stdin closed once the exchange is sent;
    /// RPC harnesses keep it open until the tree is terminated.
    pub close_stdin: bool,
    pub read: fn(TitleStdout) -> TitleReply,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TitleOutcome {
    Generated(String),
    Failed,
    Preempted,
}

pub struct TitleProcess {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) tree: Arc<OwnedTree>,
    cancel: Option<oneshot::Sender<()>>,
    result: mpsc::Receiver<TitleOutcome>,
}

impl TitleProcess {
    #[cfg(any(test, feature = "test-support"))]
    pub fn tree_is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub fn spawn_plain_text<K, V>(
        executable: &Path,
        args: &[&str],
        env: impl IntoIterator<Item = (K, V)>,
        cwd: &Path,
        input: &str,
        deadline: Instant,
    ) -> Result<Self, AdapterRuntimeError>
    where
        K: AsRef<std::ffi::OsStr>,
        V: AsRef<std::ffi::OsStr>,
    {
        let mut command = Command::new(executable);
        command.args(args).env_clear().envs(env).current_dir(cwd);
        Self::spawn(command, input, deadline, &PLAIN_TEXT_TITLE_EXCHANGE)
    }

    pub fn spawn(
        mut command: Command,
        input: &str,
        deadline: Instant,
        exchange: &'static TitleExchange,
    ) -> Result<Self, AdapterRuntimeError> {
        if input.is_empty() || input.len() > MAX_TITLE_INPUT_BYTES {
            return Err(AdapterRuntimeError::Operation);
        }
        let permit = exchange
            .capacity
            .try_acquire()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let _runtime = sage_core::rt::handle().enter();
        let mut tokio_cmd = tokio::process::Command::from(command);
        tokio_cmd.kill_on_drop(true);
        let child = sage_process::spawn::spawn_suspended_tokio(&mut tokio_cmd)
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let tree = platform::contain(&child).map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let tree = Arc::new(OwnedTree::new(tree));
        let mut process = Process {
            child,
            tree: Arc::clone(&tree),
        };
        let stdin = process
            .child
            .stdin
            .take()
            .ok_or(AdapterRuntimeError::Operation)?;
        let stdout = process
            .child
            .stdout
            .take()
            .ok_or(AdapterRuntimeError::Operation)?;
        let stderr = process.child.stderr.take();
        let payload = (exchange.encode)(input);
        let (cancel, cancelled) = oneshot::channel();
        let (send, result) = mpsc::sync_channel(1);
        let harness = exchange.harness;
        tracing::info!(
            harness,
            pid = process.child.id(),
            "Isolated title process started"
        );
        let _task = sage_core::rt::spawn(async move {
            let mut stdin = Some(stdin);
            let (reader, writer) = tokio::io::duplex(64 * 1024);
            // Keep ChildStdout open and draining until tree teardown so harnesses
            // emitting trailing output after the title reply never hit EPIPE.
            let drain = sage_core::rt::spawn(drain_stdout(stdout, writer));
            let stderr_task = stderr.map(|err| sage_core::rt::spawn(drain_bounded_stderr(err)));
            let mut reader = Some(reader);
            let operation = async {
                if Instant::now() >= deadline {
                    return None;
                }
                let pipe = stdin.as_mut()?;
                pipe.write_all(&payload).await.ok()?;
                pipe.flush().await.ok()?;
                if exchange.close_stdin {
                    drop(stdin.take());
                }
                let title = (exchange.read)(reader.take()?).await?;
                let exit = async {
                    loop {
                        if let Some(code) = exit_code(&process.child) {
                            break code;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                };
                let status = tokio::time::timeout(TITLE_EXIT_GRACE, exit).await;
                tracing::info!(harness, exit_code = ?status.as_ref().ok(), "Isolated title exit observed");
                match status {
                    Ok(0) | Err(_) => Some(title),
                    Ok(_) => None,
                }
            };
            let outcome = tokio::select! {
                biased;
                result = tokio::time::timeout_at(deadline.into(), operation) => match result.ok().flatten() {
                    Some(title) => TitleOutcome::Generated(title),
                    None => TitleOutcome::Failed,
                },
                _ = cancelled => {
                    if Instant::now() >= deadline || exit_code(&process.child).is_some_and(|code| code != 0) {
                        TitleOutcome::Failed
                    } else {
                        TitleOutcome::Preempted
                    }
                },
            };
            drop(reader);
            drop(stdin.take());
            // W56-P3-6: on preemption, give the child a brief graceful EOF exit window so
            // harnesses holding user-profile locks (e.g. Pi) release them cleanly before kill.
            if matches!(outcome, TitleOutcome::Preempted) && exit_code(&process.child).is_none() {
                let _ =
                    tokio::time::timeout(Duration::from_millis(200), process.child.wait()).await;
            }
            process.tree.terminate();
            if exit_code(&process.child).is_none() {
                let _ = process.child.start_kill();
            }
            let cleanup = async {
                process.child.wait().await.ok()?;
                while !process.tree.is_empty() {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Some(())
            };
            let clean = matches!(
                tokio::time::timeout(Duration::from_secs(2), cleanup).await,
                Ok(Some(()))
            );
            drain.abort();
            let _ = drain.await;
            let stderr_note = if let Some(task) = stderr_task {
                tokio::time::timeout(Duration::from_millis(150), task)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default()
            } else {
                String::new()
            };
            // FF2: always release the capacity permit after tree termination so one slow
            // teardown can never permanently starve all subsequent title generations.
            drop(permit);
            let final_outcome = if clean { outcome } else { TitleOutcome::Failed };
            if matches!(final_outcome, TitleOutcome::Failed) {
                let diag = crate::redact_prose_hiding_paths("titleStderr", stderr_note.trim(), 256)
                    .unwrap_or_default();
                tracing::warn!(
                    harness,
                    clean,
                    stderr = %diag,
                    "Isolated title process failed"
                );
            }
            tracing::info!(
                harness,
                elapsed_ms = (TITLE_DEADLINE - deadline.saturating_duration_since(Instant::now()))
                    .as_millis() as u64,
                "Isolated title process stopped"
            );
            let _ = send.send(final_outcome);
        });
        Ok(Self {
            #[cfg(any(test, feature = "test-support"))]
            tree,
            cancel: Some(cancel),
            result,
        })
    }

    pub fn poll(&mut self) -> Option<TitleOutcome> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(TitleOutcome::Failed),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    pub fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
        // The worker classifies any already-completed failure before it kills
        // the tree. Killing here would turn our cancellation into a read/exit
        // failure and make a legitimate foreground preemption look terminal.
    }
}

impl Drop for TitleProcess {
    fn drop(&mut self) {
        self.cancel();
    }
}

static PLAIN_TEXT_CAPACITY: Semaphore = Semaphore::const_new(1);

/// Shared EOF-delimited plain-text title exchange for CLI harnesses invoked with `-p`.
pub static PLAIN_TEXT_TITLE_EXCHANGE: TitleExchange = TitleExchange {
    harness: "acp",
    capacity: &PLAIN_TEXT_CAPACITY,
    encode: |_| Vec::new(),
    close_stdin: true,
    read: read_plain_text_title,
};

fn read_plain_text_title(stdout: TitleStdout) -> TitleReply {
    Box::pin(async move {
        let mut reader = stdout.take(1025);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.ok()?;
        if bytes.len() > 1024 {
            return None;
        }
        let text = String::from_utf8(bytes).ok()?;
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())?
            .to_owned();
        Some(line)
    })
}

async fn drain_stdout(mut stdout: ChildStdout, writer: DuplexStream) {
    let mut writer = Some(writer);
    let mut buf = [0u8; 8192];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if let Some(pipe) = writer.as_mut()
                    && pipe.write_all(&buf[..n]).await.is_err()
                {
                    writer = None;
                }
            }
        }
    }
}

async fn drain_bounded_stderr(mut stderr: tokio::process::ChildStderr) -> String {
    let mut captured = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let rem = MAX_STDERR_DIAG_BYTES.saturating_sub(captured.len());
                if rem > 0 {
                    captured.extend_from_slice(&buf[..n.min(rem)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&captured).into_owned()
}
