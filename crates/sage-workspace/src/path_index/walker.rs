use std::{
    sync::{Mutex, mpsc},
    time::Duration,
};

const MAX_QUEUED_WALKER_JOBS: usize = 16;

pub(super) type Job = Box<dyn FnOnce() -> bool + Send>;

pub(super) fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` takes no pointers; it only returns free pages
    // and may be called from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}

pub(super) fn on_walker(job: Job) -> bool {
    static WALKER: Mutex<Option<mpsc::SyncSender<Job>>> = Mutex::new(None);
    let mut walker = WALKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let job = match walker.as_ref() {
        Some(sender) => match sender.try_send(job) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(job)) => {
                drop(walker);
                drop(job);
                return false;
            }
            Err(mpsc::TrySendError::Disconnected(job)) => job,
        },
        None => job,
    };
    let (sender, jobs) = mpsc::sync_channel::<Job>(MAX_QUEUED_WALKER_JOBS);
    let started = std::thread::Builder::new()
        .name("quick-open-walk".into())
        .spawn(move || {
            loop {
                match jobs.recv_timeout(Duration::from_secs(60)) {
                    Ok(job) => {
                        if job() {
                            release_freed_memory();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let mut slot = WALKER
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if let Ok(job) = jobs.try_recv() {
                            drop(slot);
                            if job() {
                                release_freed_memory();
                            }
                            continue;
                        }
                        *slot = None;
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    let rejected = match started {
        Ok(_) => sender.try_send(job).err().map(|error| match error {
            mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job,
        }),
        Err(_) => Some(job),
    };
    if rejected.is_none() {
        *walker = Some(sender);
    }
    drop(walker);
    rejected.is_none()
}
