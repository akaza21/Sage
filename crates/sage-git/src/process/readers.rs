use std::time::Duration;

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    task::JoinHandle,
    time::timeout,
};

use super::{BoundedBytes, CloneProgress};

pub(super) type ReaderTask = JoinHandle<std::io::Result<BoundedBytes>>;

#[derive(Default)]
pub(super) struct ReaderTasks {
    pub(super) stdout: Option<ReaderTask>,
    pub(super) stderr: Option<ReaderTask>,
    pub(super) failed: bool,
}

impl ReaderTasks {
    pub(super) async fn wait_for_eof(&mut self, budget: Duration) -> bool {
        let completed = timeout(budget, async {
            for slot in [&mut self.stdout, &mut self.stderr] {
                if let Some(task) = slot.as_mut() {
                    let result = task.await;
                    slot.take();
                    self.failed |= !matches!(result, Ok(Ok(_)));
                }
            }
        })
        .await
        .is_ok();
        completed && !self.failed
    }

    pub(super) fn have_finished(&self) -> bool {
        [&self.stdout, &self.stderr]
            .into_iter()
            .flatten()
            .all(JoinHandle::is_finished)
    }
}

impl Drop for ReaderTasks {
    fn drop(&mut self) {
        for task in [&self.stdout, &self.stderr].into_iter().flatten() {
            task.abort();
        }
    }
}

pub(super) async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
) -> std::io::Result<BoundedBytes> {
    let mut result = BoundedBytes {
        bytes: Vec::with_capacity(limit.min(64 * 1024)),
        truncated: false,
    };
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(result.bytes.len());
        let retained = remaining.min(read);
        result.bytes.extend_from_slice(&buffer[..retained]);
        result.truncated |= retained < read;
    }
    Ok(result)
}

/// Git ends a line it is going to overwrite with a carriage return. Those go to `progress`,
/// the others are kept. ssh ends a finished line with a carriage return and a line feed.
pub(super) async fn read_progress<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
    progress: CloneProgress,
) -> std::io::Result<BoundedBytes> {
    let mut kept = BoundedBytes {
        bytes: Vec::new(),
        truncated: false,
    };
    let mut line = Vec::new();
    let mut overwrites = false;
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = reader.read(&mut buffer).await?;
        for byte in &buffer[..read] {
            if *byte == b'\r' {
                progress(String::from_utf8_lossy(&line).trim());
                overwrites = true;
                continue;
            }
            if std::mem::take(&mut overwrites) && *byte != b'\n' {
                line.clear();
            }
            if kept.bytes.len() + line.len() < limit {
                line.push(*byte);
            } else {
                kept.truncated = true;
            }
            if *byte == b'\n' {
                kept.bytes.append(&mut line);
            }
        }
        if read == 0 {
            if !overwrites {
                kept.bytes.append(&mut line);
            }
            return Ok(kept);
        }
    }
}
