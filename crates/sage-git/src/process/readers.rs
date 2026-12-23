use std::time::Duration;

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    task::JoinHandle,
    time::timeout,
};

use super::BoundedBytes;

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
