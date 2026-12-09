//! One disposable, contained title-generation process on Sage's existing
//! async runtime. Harness bindings supply the command, how the exchange is
//! framed on stdin, and how the bounded reply is read from stdout.
use crate::adapter::AdapterRuntimeError;
use std::{
    future::Future,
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

pub const TITLE_DEADLINE: Duration = Duration::from_secs(15);
pub const MAX_TITLE_INPUT_BYTES: usize = 4096;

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
            let (reader, writer) = tokio::io::duplex(64 * 1024);
            // Keep ChildStdout open and draining until tree teardown so harnesses
            // emitting trailing output after the title reply never hit EPIPE.
            let drain = sage_core::rt::spawn(drain_stdout(stdout, writer));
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
            drop(reader);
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
            drain.abort();
            let _ = drain.await;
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncBufReadExt;

    static TEST_CAPACITY: Semaphore = Semaphore::const_new(4);

    fn read_first_line(stdout: TitleStdout) -> TitleReply {
        Box::pin(async move {
            let mut reader = tokio::io::BufReader::new(stdout);
            let mut line = String::new();
            reader.read_line(&mut line).await.ok()?;
            line.strip_prefix("TITLE:")
                .map(|rest| rest.trim().to_owned())
        })
    }

    static DRAIN_EXCHANGE: TitleExchange = TitleExchange {
        harness: "test-title",
        capacity: &TEST_CAPACITY,
        encode: |input| format!("{input}\n").into_bytes(),
        close_stdin: false,
        read: read_first_line,
    };

    fn wait_outcome(process: &mut TitleProcess) -> TitleOutcome {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(outcome) = process.poll() {
                return outcome;
            }
            assert!(Instant::now() < end, "title process test timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn keeps_stdout_draining_after_reader_drops_so_trailing_writes_never_epipe() {
        let mut command = Command::new("node");
        command.args([
            "-e",
            "process.stdout.on('error',()=>process.exit(9));process.stdin.once('data',()=>{process.stdout.write('TITLE:Retained title\\n');setTimeout(()=>process.stdout.write('late trailing event\\n',()=>setTimeout(()=>process.exit(0),10)),20);});",
        ]);
        let mut proc = TitleProcess::spawn(
            command,
            "hello",
            Instant::now() + TITLE_DEADLINE,
            &DRAIN_EXCHANGE,
        )
        .unwrap();
        assert_eq!(
            wait_outcome(&mut proc),
            TitleOutcome::Generated("Retained title".into())
        );
    }

    #[test]
    fn genuine_nonzero_exit_still_fails_after_title_read() {
        let mut command = Command::new("node");
        command.args([
            "-e",
            "process.exitCode=7;process.stdin.destroy();process.stdout.write('TITLE:Ignored\\n');",
        ]);
        let mut proc = TitleProcess::spawn(
            command,
            "hello",
            Instant::now() + TITLE_DEADLINE,
            &DRAIN_EXCHANGE,
        )
        .unwrap();
        assert_eq!(wait_outcome(&mut proc), TitleOutcome::Failed);
    }
}
