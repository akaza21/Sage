use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadWaitError {
    Timeout,
    Panicked,
}

pub struct BoundedThread {
    handle: Option<std::thread::JoinHandle<()>>,
    completion: mpsc::Receiver<bool>,
}

impl BoundedThread {
    pub fn spawn(
        name: impl Into<String>,
        task: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn_with_stack(name, None, task)
    }

    pub(crate) fn spawn_with_stack(
        name: impl Into<String>,
        stack_size: Option<usize>,
        task: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Self> {
        let (completed, completion) = mpsc::sync_channel(1);
        let mut builder = std::thread::Builder::new();
        builder = builder.name(name.into());
        if let Some(stack_size) = stack_size {
            builder = builder.stack_size(stack_size);
        }
        let handle = builder.spawn(move || {
            let clean = catch_unwind(AssertUnwindSafe(task)).is_ok();
            let _ = completed.send(clean);
        })?;
        Ok(Self {
            handle: Some(handle),
            completion,
        })
    }

    pub fn wait(&mut self, timeout: Duration) -> Result<(), ThreadWaitError> {
        if self.handle.is_none() {
            return Ok(());
        }
        let clean = self
            .completion
            .recv_timeout(timeout)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => ThreadWaitError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => ThreadWaitError::Panicked,
            })?;
        drop(self.handle.take());
        if clean {
            Ok(())
        } else {
            Err(ThreadWaitError::Panicked)
        }
    }
}
