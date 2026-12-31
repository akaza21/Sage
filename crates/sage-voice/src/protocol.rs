//! Bounded length-prefixed stdin/stdout protocol between `sage` and `--voice-worker`.

use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const VOICE_WORKER_ARG: &str = "--voice-worker";
pub const MAX_WORKER_FRAME_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceInputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkerCommand {
    Load {
        model_id: String,
        model_dir: PathBuf,
        ort_lib_path: PathBuf,
    },
    StartSession {
        session_id: String,
        device_id: Option<String>,
    },
    StopSession {
        session_id: String,
        flush: bool,
    },
    /// Releases the loaded model from memory when idle (or as soon as the active session ends).
    Unload,
    /// Configures automatic idle model release after `timeout_ms` ms without an active session.
    SetIdleTimeout {
        timeout_ms: Option<u64>,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkerEvent {
    Loaded {
        model_id: String,
    },
    AudioLevel {
        rms: f32,
    },
    Partial {
        session_id: String,
        utterance_id: u64,
        text: String,
        #[serde(default)]
        stable_text: String,
        #[serde(default)]
        unstable_tail: String,
    },
    Final {
        session_id: String,
        utterance_id: u64,
        text: String,
    },
    SessionEnded {
        session_id: String,
        reason: String,
    },
    Error {
        session_id: Option<String>,
        message: String,
    },
}

pub fn write_frame<T: Serialize>(writer: &mut impl Write, message: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(message)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if payload.len() > MAX_WORKER_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "voice worker frame exceeded bound",
        ));
    }
    let len = (payload.len() as u32).to_be_bytes();
    writer.write_all(&len)?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub fn read_frame<T: for<'de> Deserialize<'de>>(reader: &mut impl Read) -> io::Result<Option<T>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_WORKER_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid voice worker frame length: {len}"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    let parsed = serde_json::from_slice(&payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_and_eof() {
        let mut wire = Vec::new();
        write_frame(
            &mut wire,
            &WorkerEvent::Partial {
                session_id: "s-1".into(),
                utterance_id: 2,
                text: "hello world".into(),
                stable_text: "hello".into(),
                unstable_tail: "world".into(),
            },
        )
        .expect("write");
        let mut cursor = Cursor::new(wire);
        let decoded: Option<WorkerEvent> = read_frame(&mut cursor).expect("read");
        assert!(matches!(
            decoded,
            Some(WorkerEvent::Partial {
                utterance_id: 2,
                ..
            })
        ));
        let eof: Option<WorkerEvent> = read_frame(&mut cursor).expect("eof");
        assert!(eof.is_none());
    }

    #[test]
    fn frame_rejects_oversized_length() {
        let header = ((MAX_WORKER_FRAME_BYTES as u32) + 1).to_be_bytes();
        let mut cursor = Cursor::new(header);
        let err = read_frame::<WorkerCommand>(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
