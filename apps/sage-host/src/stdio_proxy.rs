//! `--stdio-proxy`: connects to the running `--daemon` (or spawns it detached with
//! `--idle-exit-secs 1800` and without the `SSH_*` variables of the connection) and relays length-prefixed frames.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sage_host_protocol::codec::decode_length_prefixed_header;
use sage_host_protocol::frame::MAX_UPLOAD_FRAME_BYTES;
use tokio::io::AsyncWriteExt;

use crate::ipc::{IpcError, LocalStream, connect_local, read_raw_packet, write_raw_packet};

pub const DEFAULT_ON_DEMAND_IDLE_EXIT_SECS: u64 = 1800;
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(8);
const DAEMON_RESPAWN_AFTER: Duration = Duration::from_secs(1);
const OF_THIS_CONNECTION_ONLY: [&str; 5] = [
    "SSH_AUTH_SOCK",
    "SSH_CLIENT",
    "SSH_CONNECTION",
    "SSH_ORIGINAL_COMMAND",
    "SSH_TTY",
];
const STDIO_CHANNEL_CAP: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("IPC error: {0}")]
    Ipc(#[from] IpcError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("timed out waiting for sage-host daemon to become ready")]
    StartTimeout,
}

pub async fn run_stdio_proxy(profile_dir: &Path, idle_exit_secs: u64) -> Result<(), ProxyError> {
    let stream = ensure_connected(profile_dir, idle_exit_secs).await?;
    let (mut sock_read, mut sock_write) = tokio::io::split(stream);
    let (in_tx, mut in_rx) =
        tokio::sync::mpsc::channel::<Result<Vec<u8>, ProxyError>>(STDIO_CHANNEL_CAP);
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(STDIO_CHANNEL_CAP);

    tokio::task::spawn_blocking(move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            match read_std_packet(&mut stdin, MAX_UPLOAD_FRAME_BYTES) {
                Ok(Some(pkt)) => {
                    if in_tx.blocking_send(Ok(pkt)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    let _ = in_tx.blocking_send(Err(err));
                    break;
                }
            }
        }
    });

    tokio::task::spawn_blocking(move || {
        let mut stdout = std::io::stdout().lock();
        while let Some(pkt) = out_rx.blocking_recv() {
            if write_std_packet(&mut stdout, &pkt).is_err() {
                break;
            }
        }
    });

    let c2s = async {
        while let Some(next) = in_rx.recv().await {
            let pkt = next?;
            write_raw_packet(&mut sock_write, &pkt).await?;
            sock_write.flush().await?;
        }
        let _ = sock_write.shutdown().await;
        Ok::<(), ProxyError>(())
    };

    let s2c = async {
        while let Some(pkt) = read_raw_packet(&mut sock_read, MAX_UPLOAD_FRAME_BYTES).await? {
            if out_tx.send(pkt).await.is_err() {
                break;
            }
        }
        Ok::<(), ProxyError>(())
    };

    tokio::select! {
        res = c2s => res,
        res = s2c => res,
    }
}

fn read_std_packet(reader: &mut impl Read, max_len: usize) -> Result<Option<Vec<u8>>, ProxyError> {
    let mut header = [0_u8; 4];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(ProxyError::Io(err)),
    }
    let len = decode_length_prefixed_header(header, max_len).map_err(IpcError::Codec)?;
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

fn write_std_packet(writer: &mut impl Write, payload: &[u8]) -> Result<(), ProxyError> {
    let len = u32::try_from(payload.len()).map_err(|_| {
        ProxyError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "packet exceeds u32 length",
        ))
    })?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

pub async fn ensure_connected(
    profile_dir: &Path,
    idle_exit_secs: u64,
) -> Result<LocalStream, ProxyError> {
    if let Ok(stream) = connect_local(profile_dir).await {
        return Ok(stream);
    }
    let deadline = Instant::now() + DAEMON_START_TIMEOUT;
    let mut spawned_at = None;
    while Instant::now() < deadline {
        if spawned_at.is_none_or(|at: Instant| at.elapsed() >= DAEMON_RESPAWN_AFTER) {
            spawn_detached_daemon(profile_dir, idle_exit_secs)?;
            spawned_at = Some(Instant::now());
        }
        if let Ok(stream) = connect_local(profile_dir).await {
            return Ok(stream);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err(ProxyError::StartTimeout)
}

pub fn spawn_detached_daemon(profile_dir: &Path, idle_exit_secs: u64) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("--daemon")
        .arg("--profile-dir")
        .arg(profile_dir)
        .arg("--idle-exit-secs")
        .arg(idle_exit_secs.to_string())
        .arg("--started-by-proxy")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for variable in OF_THIS_CONNECTION_ONLY {
        cmd.env_remove(variable);
    }
    if !sage_process::desktop::runs_on_the_desktop() {
        let (name, value) = sage_acp_core::ANTIGRAVITY_SIGN_IN_AS_FILE;
        cmd.env(name, value);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid()` is async-signal-safe and detaches the daemon into its own session.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    #[cfg(windows)]
    return spawn_outside_the_connection(&mut cmd);
    #[cfg(not(windows))]
    cmd.spawn().map(drop)
}

#[cfg(windows)]
fn spawn_outside_the_connection(cmd: &mut Command) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS};

    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: the handle belongs to this process, and a missing or invalid one only fails.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
    match cmd
        .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            tracing::warn!("the helper cannot leave this connection, so it ends with it");
            cmd.creation_flags(DETACHED_PROCESS).spawn().map(drop)
        }
        spawned => spawned.map(drop),
    }
}
