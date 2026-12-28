//! OpenSSH `ControlMaster` launcher (Unix) and direct `ssh.exe` transport
//! (Windows), dial cap (`<= 2`), per-user `0700` short-path control sockets,
//! and multiplexed `sage-host --stdio-proxy`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use sage_host_protocol::route::{BootstrapStage, SshTarget};
use sage_process::process_tree::ProcessTree;
#[cfg(unix)]
use sage_process::spawn::spawn_suspended_std;
use sage_process::spawn::spawn_suspended_tokio;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::TransportError;
use crate::askpass::AskpassBroker;
use crate::bootstrap::{RemoteBootstrapExecutor, RemoteExecFuture, RemoteShell};
use crate::bootstrap_windows::{as_powershell_input, powershell_command, reported_exit_code};
use crate::sign_in::{SignInPrompts, free_while_asking, unless_cancelled, within};
#[cfg(unix)]
use crate::ssh_argv::build_control_exit_args;
use crate::ssh_argv::{
    ControlMasterOptions, build_control_child_args, build_control_master_args,
    build_direct_child_ssh_args, build_direct_ssh_args, supports_control_master,
    validate_ssh_target,
};
use crate::ssh_control_dir::default_control_dir;
use crate::ssh_shell::{
    MAX_PROBE_OUTPUT_BYTES, OpenedShell, SHELL_COMMAND, SshShell, checked_answer, step_limit,
};
use crate::ssh_wire::{
    StderrCapture, read_async_capped, refused_connection, wait_for_connect_ready,
};

pub use crate::ssh_control_dir::{
    MAX_CONTROL_SOCKET_PATH_BYTES, ensure_secure_control_dir, make_control_socket_path,
};
pub use crate::ssh_wire::{
    SshStdioGuard, SshStdioStream, StdioProxyStream, classify_ssh_stderr,
    parse_tailscale_login_url, read_ssh_wire_frame, write_ssh_wire_frame,
};

pub const MAX_CONCURRENT_SSH_DIALS: usize = 2;
#[cfg(unix)]
const CONTROL_EXIT_TIMEOUT: Duration = Duration::from_millis(100);

static SSH_DIAL_SEMAPHORE: Semaphore = Semaphore::const_new(MAX_CONCURRENT_SSH_DIALS);

pub fn ssh_program_name() -> &'static str {
    if cfg!(windows) { "ssh.exe" } else { "ssh" }
}

pub struct SshControlMaster {
    target: SshTarget,
    options: ControlMasterOptions,
    control_path: PathBuf,
    master: Option<Child>,
    tree: Option<ProcessTree>,
    sign_in: Option<SignIn>,
    shell: Option<OpenedShell>,
    _askpass: Option<AskpassBroker>,
}

enum Dialed {
    Shared {
        control_path: PathBuf,
        running: Option<Box<(Child, ProcessTree)>>,
        askpass: Option<AskpassBroker>,
    },
    OneShell(OpenedShell),
}

struct SignIn {
    prompts: Arc<SignInPrompts>,
    helper: PathBuf,
}

impl SignIn {
    async fn attach(&self, cmd: &mut Command) -> Result<AskpassBroker, TransportError> {
        let broker = self.prompts.broker().await?;
        cmd.envs(broker.child_env(&self.helper));
        Ok(broker)
    }
}

impl SshControlMaster {
    pub async fn connect(
        target: SshTarget,
        options: ControlMasterOptions,
        prompts: Option<Arc<SignInPrompts>>,
        current_exe: Option<&Path>,
        notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Self, TransportError> {
        validate_ssh_target(&target)?;
        let permit = SSH_DIAL_SEMAPHORE
            .acquire()
            .await
            .map_err(|_| TransportError::Closed)?;
        let sign_in = prompts.zip(current_exe).map(|(prompts, exe)| SignIn {
            prompts,
            helper: exe.to_owned(),
        });
        let options = ControlMasterOptions {
            use_askpass: sign_in.is_some(),
            ..options
        };
        let prompts = sign_in.as_ref().map(|sign_in| &sign_in.prompts);
        let dial = Self::dial(&target, options, sign_in.as_ref(), notice_tx);
        let dialed = free_while_asking(prompts, permit, dial).await;
        let dialed = dialed
            .map_err(|err| unless_cancelled(prompts, err))
            .inspect_err(|err| {
                if let TransportError::Connect(refused) = err
                    && refused.is_refused_sign_in()
                    && let Some(prompts) = prompts
                {
                    prompts.forget_answers();
                }
            })?;
        let mut connected = Self {
            target,
            options,
            control_path: PathBuf::new(),
            master: None,
            tree: None,
            sign_in,
            shell: None,
            _askpass: None,
        };
        match dialed {
            Dialed::Shared {
                control_path,
                running,
                askpass,
            } => {
                connected.control_path = control_path;
                (connected.master, connected.tree) = running.map(|running| *running).unzip();
                connected._askpass = askpass;
            }
            Dialed::OneShell(shell) => connected.shell = Some(shell),
        }
        Ok(connected)
    }

    async fn dial(
        target: &SshTarget,
        options: ControlMasterOptions,
        sign_in: Option<&SignIn>,
        notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Dialed, TransportError> {
        let prompts = sign_in.map(|sign_in| &sign_in.prompts);
        let limit = Duration::from_secs(u64::from(options.connect_timeout_secs).clamp(5, 65));
        let mut cmd = Command::new(ssh_program_name());
        let askpass = match sign_in {
            Some(sign_in) => Some(sign_in.attach(&mut cmd).await?),
            None => None,
        };
        if !supports_control_master() {
            cmd.args(build_direct_ssh_args(target, options, &SHELL_COMMAND)?);
            let opened = SshShell::open(cmd, askpass, notice_tx, prompts, limit).await?;
            return Ok(Dialed::OneShell(opened));
        }
        let control_path =
            make_control_socket_path(&default_control_dir()?, target, Uuid::new_v4())?;
        cmd.args(build_control_master_args(target, &control_path, options)?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        // Only the initial pre-auth ControlMaster connect scans stderr for Tailscale login URLs.
        let capture = child
            .stderr
            .take()
            .map(|stderr| StderrCapture::spawn(stderr, notice_tx));

        let child_exited =
            wait_for_connect_ready(&mut child, &tree, capture, &control_path, limit, prompts)
                .await?;
        Ok(Dialed::Shared {
            control_path,
            running: (!child_exited).then(|| Box::new((child, tree))),
            askpass,
        })
    }

    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    pub fn control_path(&self) -> &Path {
        &self.control_path
    }

    async fn child_command(
        &self,
        remote_args: &[&str],
    ) -> Result<(Command, Option<AskpassBroker>), TransportError> {
        let mut cmd = Command::new(ssh_program_name());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if supports_control_master() {
            cmd.args(build_control_child_args(
                &self.target,
                &self.control_path,
                remote_args,
            )?);
            return Ok((cmd, None));
        }
        let askpass = match &self.sign_in {
            Some(sign_in) => Some(sign_in.attach(&mut cmd).await?),
            None => None,
        };
        cmd.args(build_direct_child_ssh_args(
            &self.target,
            self.options,
            askpass.is_some(),
            remote_args,
        )?);
        Ok((cmd, askpass))
    }

    pub async fn spawn_stdio_proxy(
        &self,
        remote_bin: &str,
        profile_dir: Option<&str>,
        idle_exit_secs: Option<u64>,
    ) -> Result<StdioProxyStream, TransportError> {
        let idle_str = idle_exit_secs.map(|s| s.to_string());
        let mut remote_args = vec![remote_bin, "--stdio-proxy"];
        if let Some(dir) = profile_dir {
            remote_args.push("--profile-dir");
            remote_args.push(dir);
        }
        if let Some(secs) = idle_str.as_deref() {
            remote_args.push("--idle-exit-secs");
            remote_args.push(secs);
        }
        if let Some(OpenedShell::Ready(shell)) = &self.shell
            && let Some(stream) = shell.become_proxy(&remote_args.join(" ")).await?
        {
            return Ok(stream);
        }
        let (mut cmd, askpass) = self.child_command(&remote_args).await?;

        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let stdin = child.stdin.take().ok_or(TransportError::Closed)?;
        let stdout = child.stdout.take().ok_or(TransportError::Closed)?;
        // Never scan post-auth stdio-proxy child stderr for Tailscale login links.
        if let Some(stderr) = child.stderr.take() {
            let _ = StderrCapture::spawn(stderr, None);
        }
        Ok(SshStdioStream {
            child,
            tree,
            stdin,
            stdout,
            askpass,
        })
    }

    async fn run_remote_command(
        &self,
        shell: RemoteShell,
        script: &str,
        payload: Option<&[u8]>,
    ) -> Result<String, TransportError> {
        match (&self.shell, shell) {
            (Some(OpenedShell::Ready(line)), RemoteShell::Posix) => {
                return line.run(script, payload).await;
            }
            (Some(OpenedShell::NotFound(detail)), RemoteShell::Posix) => {
                return Err(TransportError::Bootstrap {
                    stage: BootstrapStage::CheckingBinary,
                    detail: detail.clone(),
                });
            }
            _ => {}
        }
        let command = match (shell, payload) {
            (RemoteShell::PowerShell, _) => powershell_command(script),
            // Pass the upload script via `sh -c '...'` so stdin carries ONLY raw binary bytes.
            // Piping script + binary to `sh -s` fails on dash (Ubuntu/Debian), which buffers stdin
            // ahead and consumes the start of the binary before `cat` runs.
            (RemoteShell::Posix, Some(_)) => format!("sh -c {}", posix_single_quote(script)),
            (RemoteShell::Posix, None) => "sh -s".to_owned(),
        };
        let input = match (shell, payload) {
            (RemoteShell::PowerShell, payload) => as_powershell_input(payload.unwrap_or_default()),
            (RemoteShell::Posix, Some(payload)) => payload.to_vec(),
            (RemoteShell::Posix, None) => format!("{script}\n").into_bytes(),
        };
        let (mut cmd, _askpass) = self.child_command(&[&command]).await?;
        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;

        let stdin_writer = child.stdin.take().map(|mut stdin| {
            tokio::spawn(async move {
                let _ = stdin.write_all(&input).await;
                let _ = stdin.shutdown().await;
            })
        });
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let out_task =
            tokio::spawn(
                async move { read_async_capped(stdout_pipe, MAX_PROBE_OUTPUT_BYTES).await },
            );
        let err_task = tokio::spawn(async move { read_async_capped(stderr_pipe, 65_536).await });

        let prompts = self.sign_in.as_ref().map(|sign_in| &sign_in.prompts);
        let status = within(prompts, step_limit(payload), child.wait())
            .await
            .inspect_err(|_| {
                let _ = tree.terminate();
            })??;
        tree.mark_root_reaped();
        if let Some(writer) = stdin_writer {
            let _ = writer.await;
        }
        let out_bytes = out_task.await.map_err(|_| TransportError::Closed)??;
        let err_bytes = err_task.await.map_err(|_| TransportError::Closed)??;
        let err_str = String::from_utf8_lossy(&err_bytes).into_owned();
        if status.code() == Some(255) {
            let refused = refused_connection(status, &err_str);
            return Err(unless_cancelled(prompts, refused.into()));
        }
        let stdout = String::from_utf8_lossy(&out_bytes).into_owned();
        let code = reported_exit_code(&stdout).or(status.code());
        checked_answer(code, stdout, err_str)
    }
}

impl RemoteBootstrapExecutor for SshControlMaster {
    fn exec_script<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
    ) -> RemoteExecFuture<'a, String> {
        Box::pin(async move { self.run_remote_command(shell, script, None).await })
    }

    fn upload_and_install<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
        payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        Box::pin(async move {
            self.run_remote_command(shell, script, Some(payload))
                .await?;
            Ok(())
        })
    }
}

impl Drop for SshControlMaster {
    fn drop(&mut self) {
        #[cfg(unix)]
        if !self.control_path.as_os_str().is_empty() && self.control_path.exists() {
            send_control_exit_best_effort(&self.target, &self.control_path);
        }
        if let Some(tree) = self.tree.take() {
            let _ = tree.terminate();
        }
        if let Some(mut child) = self.master.take() {
            let _ = child.start_kill();
        }
        if !self.control_path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.control_path);
        }
    }
}

pub fn posix_single_quote(script: &str) -> String {
    let mut out = String::with_capacity(script.len() + 2);
    out.push('\'');
    for ch in script.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

#[cfg(unix)]
fn send_control_exit_best_effort(target: &SshTarget, control_path: &Path) {
    let Ok(args) = build_control_exit_args(target, control_path) else {
        return;
    };
    let mut cmd = std::process::Command::new(ssh_program_name());
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = spawn_suspended_std(&mut cmd) else {
        return;
    };
    let Ok(tree) = ProcessTree::contain_blocking(&child) else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let deadline = std::time::Instant::now() + CONTROL_EXIT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                tree.mark_root_reaped();
                return;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = tree.terminate();
                let _ = child.kill();
                let _ = child.wait();
                tree.mark_root_reaped();
                return;
            }
        }
    }
}
