use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use sage_acp_core::ARTIFACT_MCP_FRAME_BYTES;
use sha2::{Digest, Sha256};

use super::mcp::{ArtifactsMcpPort, ArtifactsMcpServer};
use super::{ARTIFACTS_MCP_ADDR_ENV, ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_TOKEN_ENV};

const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_AUTH_LINE_BYTES: usize = 256;
const MAX_LINE_BYTES: usize = ARTIFACT_MCP_FRAME_BYTES + 1024;
const AUTH_READ_TIMEOUT: Duration = Duration::from_secs(2);
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(35);

struct ActiveConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ActiveConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= MAX_CONCURRENT_CONNECTIONS {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(next) => current = next,
            }
        }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn ct_eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

pub struct ArtifactsMcpTcpHost {
    listener: TcpListener,
    addr: String,
    token: String,
    token_digest: [u8; 32],
}

impl ArtifactsMcpTcpHost {
    pub fn bind() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?.to_string();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let token_digest = Sha256::digest(token.as_bytes()).into();
        Ok(Self {
            listener,
            addr,
            token,
            token_digest,
        })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn child_env(&self) -> Vec<(String, String)> {
        vec![
            (ARTIFACTS_MCP_ADDR_ENV.to_owned(), self.addr.clone()),
            (ARTIFACTS_MCP_TOKEN_ENV.to_owned(), self.token.clone()),
        ]
    }

    pub fn serve<P: ArtifactsMcpPort>(
        self,
        server: Arc<ArtifactsMcpServer<P>>,
        stop: Arc<AtomicBool>,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::Acquire) && is_alive() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if stop.load(Ordering::Acquire) || !is_alive() {
                        drop(stream);
                        break;
                    }
                    let Some(guard) = ActiveConnectionGuard::try_acquire(&active) else {
                        drop(stream);
                        continue;
                    };
                    let srv = Arc::clone(&server);
                    let digest = self.token_digest;
                    let stop_conn = Arc::clone(&stop);
                    let _ = std::thread::Builder::new()
                        .name("sage-artifacts-mcp-conn".into())
                        .spawn(move || {
                            let _guard = guard;
                            handle_tcp_connection(stream, srv, digest, stop_conn);
                        });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(_) => break,
            }
        }
    }
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    limit: usize,
) -> std::io::Result<Option<usize>> {
    buf.clear();
    let mut limited = reader.take(limit as u64 + 1);
    let read = limited.read_line(buf)?;
    if read == 0 {
        return Ok(Some(0));
    }
    if buf.len() > limit {
        return Ok(None);
    }
    Ok(Some(read))
}

fn handle_tcp_connection<P: ArtifactsMcpPort>(
    stream: TcpStream,
    server: Arc<ArtifactsMcpServer<P>>,
    expected_digest: [u8; 32],
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(AUTH_READ_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut auth_line = String::new();
    match read_bounded_line(&mut reader, &mut auth_line, MAX_AUTH_LINE_BYTES) {
        Ok(Some(n)) if n > 0 => {}
        _ => return,
    }
    let got: [u8; 32] = Sha256::digest(auth_line.trim_end_matches(['\r', '\n']).as_bytes()).into();
    if !ct_eq_digest(&got, &expected_digest) {
        return;
    }
    let _ = reader.get_ref().set_read_timeout(Some(IDLE_READ_TIMEOUT));
    let mut line = String::new();
    while !stop.load(Ordering::Acquire) {
        match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
            Ok(Some(0)) => break,
            Ok(None) => break,
            Ok(Some(_)) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(reply) = server.handle(trimmed.as_bytes())
                    && (writer.write_all(&reply).is_err()
                        || writer.write_all(b"\n").is_err()
                        || writer.flush().is_err())
                {
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

pub fn run_artifacts_mcp_bridge_if_requested() {
    if !std::env::args().any(|arg| arg == ARTIFACTS_MCP_BRIDGE_ARG) {
        return;
    }
    let code = run_bridge_inner().map_or(1, |_| 0);
    std::process::exit(code);
}

fn run_bridge_inner() -> std::io::Result<()> {
    let addr = std::env::var(ARTIFACTS_MCP_ADDR_ENV)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing addr"))?;
    let token = std::env::var(ARTIFACTS_MCP_TOKEN_ENV)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing token"))?;
    let mut tcp_write = TcpStream::connect(addr)?;
    tcp_write.write_all(token.as_bytes())?;
    tcp_write.write_all(b"\n")?;
    tcp_write.flush()?;
    let tcp_read = tcp_write.try_clone()?;

    let reader_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(tcp_read);
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let mut line = String::new();
        while matches!(read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES), Ok(Some(n)) if n > 0)
        {
            if out.write_all(line.as_bytes()).is_err() || out.flush().is_err() {
                break;
            }
        }
    });

    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    while matches!(read_bounded_line(&mut input, &mut line, MAX_LINE_BYTES)?, Some(n) if n > 0) {
        tcp_write.write_all(line.as_bytes())?;
        tcp_write.flush()?;
    }
    let _ = tcp_write.shutdown(std::net::Shutdown::Write);
    let _ = reader_thread.join();
    Ok(())
}
