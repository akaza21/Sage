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

    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_and_join(&mut self, timeout: Duration) -> Result<(), ThreadWaitError> {
        if self.handle.is_none() {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let clean = self
            .completion
            .recv_timeout(timeout)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => ThreadWaitError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => ThreadWaitError::Panicked,
            })?;

        while !self
            .handle
            .as_ref()
            .expect("bounded thread handle retained")
            .is_finished()
        {
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(ThreadWaitError::Timeout);
            }
            std::thread::park_timeout(remaining.min(Duration::from_millis(1)));
        }
        let joined = self
            .handle
            .take()
            .expect("bounded thread handle retained")
            .join()
            .is_ok();
        if clean && joined {
            Ok(())
        } else {
            Err(ThreadWaitError::Panicked)
        }
    }
}
