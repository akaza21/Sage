use std::fs::{self, DirBuilder, Permissions};
use std::io::Read as _;
use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc;

use super::TrayCommand;
use crate::shell::single_instance::unix_control_socket_path;

pub(super) struct UnixControlInner {
    stop: Arc<AtomicBool>,
    sock_path: Mutex<Option<PathBuf>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for UnixControlInner {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

impl UnixControlInner {
    fn noop() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(true)),
            sock_path: Mutex::new(None),
            thread: Mutex::new(None),
        }
    }

    pub(super) fn start(profile_dir: &Path, tx: mpsc::Sender<TrayCommand>) -> Self {
        let Some(sock_path) = unix_control_socket_path(profile_dir) else {
            return Self::noop();
        };
        if let Some(parent) = sock_path.parent() {
            let _ = DirBuilder::new().recursive(true).mode(0o700).create(parent);
        }
        match fs::symlink_metadata(&sock_path) {
            Ok(meta) if meta.file_type().is_symlink() => return Self::noop(),
            Ok(meta) if meta.file_type().is_socket() => {
                if fs::remove_file(&sock_path).is_err() {
                    return Self::noop();
                }
            }
            Ok(_) => return Self::noop(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Self::noop(),
        }
        let Ok(listener) = UnixListener::bind(&sock_path) else {
            return Self::noop();
        };
        let _ = fs::set_permissions(&sock_path, Permissions::from_mode(0o600));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_loop = Arc::clone(&stop);
        let Ok(handle) = std::thread::Builder::new()
            .name("sage-unix-ctl".into())
            .spawn(move || run_control_loop(listener, stop_loop, tx))
        else {
            let _ = fs::remove_file(&sock_path);
            return Self::noop();
        };
        Self {
            stop,
            sock_path: Mutex::new(Some(sock_path)),
            thread: Mutex::new(Some(handle)),
        }
    }

    pub(super) fn shutdown_inner(&self) {
        self.stop.store(true, Ordering::Release);
        let sock_path = sage_core::sync::lock(&self.sock_path).take();
        if let Some(path) = &sock_path {
            let _ = UnixStream::connect(path);
        }
        let handle = sage_core::sync::lock(&self.thread).take();
        if let Some(join) = handle
            && join.thread().id() != std::thread::current().id()
        {
            let _ = join.join();
        }
        if let Some(path) = sock_path
            && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket())
        {
            let _ = fs::remove_file(path);
        }
    }
}

fn run_control_loop(listener: UnixListener, stop: Arc<AtomicBool>, tx: mpsc::Sender<TrayCommand>) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                handle_connection(stream, &tx);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn handle_connection(mut stream: UnixStream, tx: &mpsc::Sender<TrayCommand>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut buf = [0u8; 32];
    let mut len = 0;
    while len < buf.len() {
        match stream.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => {
                len += n;
                if buf[..len].contains(&b'\n') {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let cmd = match std::str::from_utf8(&buf[..len]).ok().map(str::trim) {
        Some("activate") => TrayCommand::RestoreWindow,
        Some("replace") => TrayCommand::RequestReplace,
        _ => return,
    };
    let _ = tx.try_send(cmd);
}
