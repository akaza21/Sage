//! OpenSSH `ControlMaster` launcher (Unix) and direct `ssh.exe` transport
//! (Windows), dial cap (`<= 2`), port-forward leases (cap `8`), and
//! multiplexed `sage-host --stdio-proxy`.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use sage_host_protocol::route::{BootstrapStage, HostConnectError, SshTarget};
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::{spawn_suspended_std, spawn_suspended_tokio};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::TransportError;
use crate::askpass::AskpassBroker;
use crate::bootstrap::{RemoteBootstrapExecutor, RemoteExecFuture};
use crate::ssh_argv::{
    ControlMasterOptions, build_control_child_args, build_control_master_args,
    build_direct_child_ssh_args, build_direct_port_forward_args_checked, build_direct_ssh_args,
    build_port_forward_args, supports_control_master, validate_ssh_target,
};
use crate::ssh_wire::{
    StderrCapture, read_async_capped, wait_for_connect_ready, wait_for_direct_forward,
};

pub use crate::ssh_wire::{
    MAX_PORT_FORWARDS, PortForwardLease, PortForwardRegistry, SshStdioGuard, SshStdioStream,
    classify_ssh_stderr, parse_tailscale_login_url, read_ssh_wire_frame, write_ssh_wire_frame,
};

pub const MAX_CONCURRENT_SSH_DIALS: usize = 2;
const MAX_PROBE_OUTPUT_BYTES: usize = 512 * 1024;
const SSH_EXEC_TIMEOUT: Duration = Duration::from_secs(30);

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
    _askpass: Option<AskpassBroker>,
    forwards: Arc<PortForwardRegistry>,
    notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
}

impl SshControlMaster {
    pub async fn connect(
        target: SshTarget,
        options: ControlMasterOptions,
        askpass: Option<AskpassBroker>,
        current_exe: Option<&Path>,
        notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Self, TransportError> {
        validate_ssh_target(&target)?;
        let _dial_permit = SSH_DIAL_SEMAPHORE
            .acquire()
            .await
            .map_err(|_| TransportError::Closed)?;

        let use_control_master = supports_control_master();
        let control_path = if use_control_master {
            default_control_dir()?.join(format!("cm-{}", Uuid::new_v4().simple()))
        } else {
            PathBuf::new()
        };
        let has_askpass_env = askpass.is_some() && current_exe.is_some();
        let connect_options = if has_askpass_env {
            options
        } else {
            options.batch_only()
        };
        let args = if use_control_master {
            build_control_master_args(&target, &control_path, connect_options)?
        } else {
            build_direct_ssh_args(&target, connect_options, &["echo", "ok"])?
        };

        let mut cmd = Command::new(ssh_program_name());
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let (Some(broker), Some(exe)) = (askpass.as_ref(), current_exe) {
            for (k, v) in broker.child_env(exe) {
                cmd.env(k, v);
            }
        }

        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let capture = child
            .stderr
            .take()
            .map(|stderr| StderrCapture::spawn(stderr, notice_tx.clone()));

        let wait_deadline =
            Duration::from_secs(u64::from(options.connect_timeout_secs).clamp(5, 65));
        let child_exited = wait_for_connect_ready(
            &mut child,
            &tree,
            capture,
            &control_path,
            use_control_master,
            wait_deadline,
        )
        .await?;

        let (master, tree) = if child_exited {
            (None, None)
        } else {
            (Some(child), Some(tree))
        };

        Ok(Self {
            target,
            options,
            control_path,
            master,
            tree,
            _askpass: askpass,
            forwards: Arc::new(PortForwardRegistry::default()),
            notice_tx,
        })
    }

    pub fn target(&self) -> &SshTarget {
        &self.target
    }

    pub fn control_path(&self) -> &Path {
        &self.control_path
    }

    fn build_child_or_direct_args(
        &self,
        remote_args: &[&str],
    ) -> Result<Vec<std::ffi::OsString>, TransportError> {
        if supports_control_master() {
            build_control_child_args(&self.target, &self.control_path, remote_args)
        } else {
            build_direct_child_ssh_args(&self.target, self.options, false, remote_args)
        }
    }

    pub async fn spawn_stdio_proxy(
        &self,
        remote_binary: &str,
        profile_dir: Option<&str>,
    ) -> Result<SshStdioStream, TransportError> {
        let mut remote_args = vec![remote_binary, "--stdio-proxy"];
        if let Some(dir) = profile_dir {
            remote_args.push("--profile-dir");
            remote_args.push(dir);
        }
        let args = self.build_child_or_direct_args(&remote_args)?;
        let mut cmd = Command::new(ssh_program_name());
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let stdin = child.stdin.take().ok_or(TransportError::Closed)?;
        let stdout = child.stdout.take().ok_or(TransportError::Closed)?;
        if let Some(stderr) = child.stderr.take() {
            let _ = StderrCapture::spawn(stderr, self.notice_tx.clone());
        }
        Ok(SshStdioStream {
            child,
            tree,
            stdin,
            stdout,
        })
    }

    pub async fn open_port_forward(
        &self,
        remote_port: u16,
    ) -> Result<PortForwardLease, TransportError> {
        if remote_port == 0 {
            return Err(TransportError::Connect(HostConnectError::LoopbackRefused));
        }
        if self.forwards.active_count() >= MAX_PORT_FORWARDS {
            return Err(TransportError::CapacityExceeded {
                max: MAX_PORT_FORWARDS,
            });
        }
        let ephemeral = TcpListener::bind("127.0.0.1:0")?;
        let local_port = ephemeral.local_addr()?.port();
        drop(ephemeral);

        if !supports_control_master() {
            return self.open_direct_port_forward(local_port, remote_port).await;
        }

        let args = build_port_forward_args(
            &self.target,
            &self.control_path,
            false,
            local_port,
            remote_port,
        )?;
        let mut cmd = Command::new(ssh_program_name());
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .map_err(|_| {
                let _ = tree.terminate();
                TransportError::Timeout
            })??;
        tree.mark_root_reaped();
        if !status.success() {
            return Err(TransportError::Ssh {
                stage: "port_forward",
                detail: format!("ssh -O forward exited with {status}"),
            });
        }

        let target_c = self.target.clone();
        let ctl_c = self.control_path.clone();
        PortForwardLease::new(
            local_port,
            remote_port,
            Arc::clone(&self.forwards),
            Some(Box::new(move |lp, rp| {
                if let Ok(cancel_args) = build_port_forward_args(&target_c, &ctl_c, true, lp, rp) {
                    let mut cancel_cmd = std::process::Command::new(ssh_program_name());
                    cancel_cmd
                        .args(&cancel_args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    if let Ok(mut c) = spawn_suspended_std(&mut cancel_cmd)
                        && let Ok(t) = ProcessTree::contain_blocking(&c)
                    {
                        let _ = c.wait();
                        t.mark_root_reaped();
                    }
                }
            })),
        )
    }

    async fn open_direct_port_forward(
        &self,
        local_port: u16,
        remote_port: u16,
    ) -> Result<PortForwardLease, TransportError> {
        let args = build_direct_port_forward_args_checked(
            &self.target,
            self.options,
            false,
            local_port,
            remote_port,
        )?;
        let mut cmd = Command::new(ssh_program_name());
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;
        let capture = child
            .stderr
            .take()
            .map(|stderr| StderrCapture::spawn(stderr, self.notice_tx.clone()));
        let mut guard = wait_for_direct_forward(child, tree, capture, local_port).await?;
        PortForwardLease::new(
            local_port,
            remote_port,
            Arc::clone(&self.forwards),
            Some(Box::new(move |_lp, _rp| {
                guard.shutdown();
            })),
        )
    }

    async fn run_remote_command(
        &self,
        script: &str,
        stdin_bytes: Option<&[u8]>,
    ) -> Result<String, TransportError> {
        let args = self.build_child_or_direct_args(&["sh", "-s"])?;
        let mut cmd = Command::new(ssh_program_name());
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = spawn_suspended_tokio(&mut cmd)?;
        let tree = ProcessTree::contain(&child)?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            if let Some(payload) = stdin_bytes {
                stdin.write_all(payload).await?;
            }
            stdin.shutdown().await?;
        }
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let status = tokio::time::timeout(SSH_EXEC_TIMEOUT, child.wait())
            .await
            .map_err(|_| {
                let _ = tree.terminate();
                TransportError::Timeout
            })??;
        tree.mark_root_reaped();

        let out_bytes = read_async_capped(stdout_pipe, MAX_PROBE_OUTPUT_BYTES).await?;
        let err_bytes = read_async_capped(stderr_pipe, 65_536).await?;
        let err_str = String::from_utf8_lossy(&err_bytes).into_owned();
        if let Some(auth_err) = classify_ssh_stderr(&err_str) {
            return Err(TransportError::Connect(auth_err));
        }
        if status.code() == Some(42) {
            return Err(TransportError::Connect(
                HostConnectError::BinaryVerifyFailed,
            ));
        }
        if !status.success() {
            return Err(TransportError::Bootstrap {
                stage: BootstrapStage::CheckingBinary,
                detail: err_str,
            });
        }
        Ok(String::from_utf8_lossy(&out_bytes).into_owned())
    }
}

impl RemoteBootstrapExecutor for SshControlMaster {
    fn exec_script<'a>(&'a self, script: &'a str) -> RemoteExecFuture<'a, String> {
        Box::pin(async move { self.run_remote_command(script, None).await })
    }

    fn upload_and_install<'a>(
        &'a self,
        script: &'a str,
        payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        Box::pin(async move {
            self.run_remote_command(script, Some(payload)).await?;
            Ok(())
        })
    }
}

impl Drop for SshControlMaster {
    fn drop(&mut self) {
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

fn default_control_dir() -> Result<PathBuf, TransportError> {
    let dir = std::env::temp_dir().join("sage-ssh-ctl");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}
