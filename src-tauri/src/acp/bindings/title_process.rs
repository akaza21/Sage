//! One disposable, contained title-generation process on Sage's existing
//! async runtime. Harness bindings supply the command, how the exchange is
//! framed on stdin, and how the bounded reply is read from stdout.
use crate::acp::bindings::adapter::AdapterRuntimeError;
use std::{
    future::Future,
    pin::Pin,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    process::ChildStdout,
    sync::{Semaphore, oneshot},
};

pub(in crate::acp::bindings) mod platform;
use platform::{OwnedTree, Process, exit_code};

pub(in crate::acp::bindings) const TITLE_DEADLINE: Duration = Duration::from_secs(15);
pub(in crate::acp::bindings) const MAX_TITLE_INPUT_BYTES: usize = 4096;

pub(in crate::acp::bindings) type TitleReply =
    Pin<Box<dyn Future<Output = Option<String>> + Send + 'static>>;

/// Harness-specific framing of one title exchange.
pub(in crate::acp::bindings) struct TitleExchange {
    pub(in crate::acp::bindings) harness: &'static str,
    /// Retained until cleanup ends, including when the owning chat is dropped.
    pub(in crate::acp::bindings) capacity: &'static Semaphore,
    pub(in crate::acp::bindings) encode: fn(&str) -> Vec<u8>,
    /// EOF-delimited harnesses need stdin closed once the exchange is sent;
    /// RPC harnesses keep it open until the tree is terminated.
    pub(in crate::acp::bindings) close_stdin: bool,
    pub(in crate::acp::bindings) read: fn(ChildStdout) -> TitleReply,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::acp::bindings) enum TitleOutcome {
    Generated(String),
    Failed,
    Preempted,
}

pub(in crate::acp::bindings) struct TitleProcess {
    #[cfg(test)]
    pub(in crate::acp::bindings) tree: Arc<OwnedTree>,
    cancel: Option<oneshot::Sender<()>>,
    result: mpsc::Receiver<TitleOutcome>,
}

impl TitleProcess {
    pub(in crate::acp::bindings) fn spawn(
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
            .stderr(Stdio::null());
        platform::isolate(&mut command);
        let _runtime = sage_core::rt::handle().enter();
        let child = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .spawn()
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
                let title = (exchange.read)(stdout).await?;
                let exit = async {
                    loop {
                        if let Some(code) = exit_code(&process.child) {
                            break code;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                };
                let status = tokio::time::timeout(Duration::from_millis(500), exit).await;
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
            if exchange.close_stdin {
                drop(stdin.take());
            }
            process.tree.terminate();
            drop(stdin);
            let _ = process.child.start_kill();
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
            if clean {
                drop(permit);
            } else {
                permit.forget();
            }
            tracing::info!(
                harness,
                elapsed_ms = (TITLE_DEADLINE - deadline.saturating_duration_since(Instant::now()))
                    .as_millis() as u64,
                "Isolated title process stopped"
            );
            let _ = send.send(if clean { outcome } else { TitleOutcome::Failed });
        });
        Ok(Self {
            #[cfg(test)]
            tree,
            cancel: Some(cancel),
            result,
        })
    }

    pub(in crate::acp::bindings) fn poll(&mut self) -> Option<TitleOutcome> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(TitleOutcome::Failed),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    pub(in crate::acp::bindings) fn cancel(&mut self) {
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
