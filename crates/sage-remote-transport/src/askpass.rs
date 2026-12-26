//! Built-in `--ssh-askpass` broker over loopback TCP with single-use 256-bit SHA-256 bearer token.

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream as StdTcpStream};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::TransportError;

pub const ASKPASS_ARG: &str = "--ssh-askpass";
pub const ASKPASS_ADDR_ENV: &str = "SAGE_ASKPASS_ADDR";
pub const ASKPASS_TOKEN_ENV: &str = "SAGE_ASKPASS_TOKEN";
const MAX_ASKPASS_LINE_BYTES: usize = 4096;
const ASKPASS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const ASKPASS_PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

pub type AskpassPromptHandler = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = Option<Zeroizing<String>>> + Send>> + Send + Sync,
>;

pub struct AskpassBroker {
    addr: SocketAddr,
    token: Zeroizing<String>,
    used: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl AskpassBroker {
    pub async fn bind(handler: AskpassPromptHandler) -> Result<Self, TransportError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let token = Zeroizing::new(format!(
            "{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        ));
        let token_digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let used = Arc::new(AtomicBool::new(false));

        let used_c = Arc::clone(&used);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if used_c.load(Ordering::Acquire) {
                    continue;
                }
                let handler_c = Arc::clone(&handler);
                let used_inner = Arc::clone(&used_c);
                tokio::spawn(async move {
                    let _ = handle_askpass_conn(stream, token_digest, used_inner, handler_c).await;
                });
            }
        });

        Ok(Self {
            addr,
            token,
            used,
            task,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_consumed(&self) -> bool {
        self.used.load(Ordering::Acquire)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn child_env(&self, current_exe: &Path) -> Vec<(OsString, OsString)> {
        let mut envs = vec![
            (
                OsString::from("SSH_ASKPASS"),
                current_exe.as_os_str().to_os_string(),
            ),
            (
                OsString::from("SSH_ASKPASS_REQUIRE"),
                OsString::from("force"),
            ),
            (
                OsString::from(ASKPASS_ADDR_ENV),
                OsString::from(self.addr.to_string()),
            ),
            (
                OsString::from(ASKPASS_TOKEN_ENV),
                OsString::from(self.token.as_str()),
            ),
        ];
        if std::env::var_os("DISPLAY").is_none() {
            envs.push((OsString::from("DISPLAY"), OsString::from("sage-askpass:0")));
        }
        envs
    }
}

impl Drop for AskpassBroker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle_askpass_conn(
    mut stream: TcpStream,
    expected_digest: [u8; 32],
    used: Arc<AtomicBool>,
    handler: AskpassPromptHandler,
) -> Result<(), ()> {
    let token_line = tokio::time::timeout(
        Duration::from_secs(2),
        read_line_bounded(&mut stream, MAX_ASKPASS_LINE_BYTES),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let got_digest: [u8; 32] =
        Sha256::digest(token_line.trim_end_matches(['\r', '\n']).as_bytes()).into();
    if !ct_eq_digest(&got_digest, &expected_digest) {
        return Err(());
    }
    if used.swap(true, Ordering::AcqRel) {
        return Err(());
    }
    let prompt_line = tokio::time::timeout(
        Duration::from_secs(2),
        read_line_bounded(&mut stream, MAX_ASKPASS_LINE_BYTES),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let prompt = prompt_line.trim_end_matches(['\r', '\n']).to_owned();

    let answer = tokio::time::timeout(ASKPASS_PROMPT_TIMEOUT, handler(prompt))
        .await
        .ok()
        .flatten();

    if let Some(secret) = answer {
        let line = Zeroizing::new(format!("{}\n", secret.as_str()));
        let _ = stream.write_all(line.as_bytes()).await;
        let _ = stream.flush().await;
    }
    Ok(())
}

async fn read_line_bounded(stream: &mut TcpStream, limit: usize) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(128);
    let mut byte = [0_u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "askpass line exceeded limit",
            ));
        }
        if byte[0] == b'\n' {
            break;
        }
    }
    String::from_utf8(buf).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid utf-8 in askpass")
    })
}

fn ct_eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

pub fn run_askpass_helper_if_requested() {
    if std::env::args_os().nth(1).as_deref() != Some(OsStr::new(ASKPASS_ARG)) {
        return;
    }
    let code = match run_askpass_helper() {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(code);
}

fn run_askpass_helper() -> Result<(), ()> {
    let addr_raw = std::env::var(ASKPASS_ADDR_ENV).map_err(|_| ())?;
    let addr: SocketAddr = addr_raw.parse().map_err(|_| ())?;
    if !addr.ip().is_loopback() {
        return Err(());
    }
    let token = Zeroizing::new(std::env::var(ASKPASS_TOKEN_ENV).map_err(|_| ())?);
    let prompt = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "SSH authentication prompt".to_owned());

    let mut stream =
        StdTcpStream::connect_timeout(&addr, ASKPASS_CONNECT_TIMEOUT).map_err(|_| ())?;
    let _ = stream.set_read_timeout(Some(ASKPASS_PROMPT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(ASKPASS_CONNECT_TIMEOUT));

    let payload = Zeroizing::new(format!("{}\n{}\n", token.as_str(), prompt));
    stream.write_all(payload.as_bytes()).map_err(|_| ())?;
    stream.flush().map_err(|_| ())?;

    let mut reader = BufReader::new(stream);
    let mut answer = Zeroizing::new(String::new());
    let mut total = 0usize;
    loop {
        let mut chunk = [0_u8; 256];
        let n = reader
            .get_mut()
            .take((MAX_ASKPASS_LINE_BYTES - total) as u64)
            .read(&mut chunk)
            .map_err(|_| ())?;
        if n == 0 {
            break;
        }
        total += n;
        let s = std::str::from_utf8(&chunk[..n]).map_err(|_| ())?;
        answer.push_str(s);
        if answer.ends_with('\n') || total >= MAX_ASKPASS_LINE_BYTES {
            break;
        }
    }
    let clean = answer.trim_end_matches(['\r', '\n']);
    if clean.is_empty() {
        return Err(());
    }
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(clean.as_bytes()).map_err(|_| ())?;
    stdout.write_all(b"\n").map_err(|_| ())?;
    stdout.flush().map_err(|_| ())?;
    let _ = reader.read_line(&mut String::new());
    Ok(())
}
