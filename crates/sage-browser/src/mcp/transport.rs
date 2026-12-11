#[cfg(windows)]
use super::BrowserMcpServer;
use super::{BrowserMcpError, BrowserMcpToken, read_bounded_line};
use sage_core::limits::BROWSER_LIMITS;
use std::io::{BufRead, Write};

const NO_REPLY: &[u8] = b"\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMcpSessionState {
    Pending,
    Live,
    Ended,
}

#[cfg(windows)]
fn now_ms() -> Result<u64, BrowserMcpError> {
    u64::try_from(sage_core::time::now_millis()).map_err(|_| BrowserMcpError::Unavailable)
}

pub trait MessagePipe {
    fn read(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError>;
    fn write(&mut self, bytes: &[u8]) -> Result<(), BrowserMcpError>;
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Handshake {
    session_id: String,
    token: String,
}

pub fn relay_stdio<R: BufRead, W: Write>(
    pipe: &mut impl MessagePipe,
    reader: &mut R,
    writer: &mut W,
    session_id: &str,
    token: BrowserMcpToken,
) -> Result<(), BrowserMcpError> {
    let hello = serde_json::to_vec(&Handshake {
        session_id: session_id.to_owned(),
        token: token.into_env_value(),
    })
    .map_err(|_| BrowserMcpError::Unavailable)?;
    pipe.write(&hello)?;
    if read_required(pipe, 2)? != b"OK" {
        return Err(BrowserMcpError::Unauthorized);
    }
    let mut frame = Vec::new();
    while read_bounded_line(reader, &mut frame, sage_acp_core::ARTIFACT_MCP_FRAME_BYTES)? {
        pipe.write(&frame)?;
        let reply = read_required(pipe, BROWSER_LIMITS.result_bytes)?;
        if reply != NO_REPLY {
            writer
                .write_all(&reply)
                .and_then(|_| writer.write_all(b"\n"))
                .and_then(|_| writer.flush())
                .map_err(|_| BrowserMcpError::Unavailable)?;
        }
        frame.clear();
    }
    Ok(())
}

fn read_required(pipe: &mut impl MessagePipe, maximum: usize) -> Result<Vec<u8>, BrowserMcpError> {
    loop {
        if let Some(frame) = pipe.read(maximum)? {
            return Ok(frame);
        }
    }
}

#[cfg(windows)]
pub(crate) mod windows;
