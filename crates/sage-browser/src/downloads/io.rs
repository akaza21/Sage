use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

const MAX_PER_DESTINATION: usize = super::MAX_ACTIVE_DOWNLOADS;
const MAX_LEASES: usize = 2 * MAX_PER_DESTINATION;
const TIMEOUT: Duration = Duration::from_secs(2);
const STACK_BYTES: usize = 256 * 1024;
type Job = Box<dyn FnOnce() + Send>;

pub(crate) mod probe;

#[derive(Clone, Copy, Debug)]
pub struct Deadline(Instant);

impl Deadline {
    pub fn after(duration: Duration) -> Self {
        Self(Instant::now() + duration)
    }

    pub fn check(self) -> io::Result<()> {
        if Instant::now() >= self.0 {
            Err(timed_out())
        } else {
            Ok(())
        }
    }
}

fn timed_out() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "download destination I/O timed out",
    )
}

#[derive(Debug)]
struct Lane {
    sender: SyncSender<Job>,
    active: Arc<AtomicUsize>,
    probe: Mutex<Option<Arc<probe::Probe>>>,
}

#[derive(Debug)]
struct Permit {
    total: Arc<AtomicUsize>,
    destination: Arc<AtomicUsize>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.total.fetch_sub(1, Ordering::AcqRel);
        self.destination.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub struct Destination {
    lane: Arc<Lane>,
    permit: Arc<Permit>,
    timeout: Duration,
}

pub struct Executor {
    lanes: Mutex<Vec<(PathBuf, Weak<Lane>)>>,
    active: Arc<AtomicUsize>,
    workers: Arc<AtomicUsize>,
    timeout: Duration,
}

impl Executor {
    pub fn new(timeout: Duration) -> Self {
        Self {
            lanes: Mutex::new(Vec::new()),
            active: Arc::new(AtomicUsize::new(0)),
            workers: Arc::new(AtomicUsize::new(0)),
            timeout,
        }
    }

    pub fn acquire(&self, folder: &Path) -> Option<Destination> {
        let mut lanes = self.lanes.lock().ok()?;
        let lane = self.lane(&mut lanes, folder)?;
        let permit = self.permit(&lane)?;
        Some(Destination {
            permit,
            lane,
            timeout: self.timeout,
        })
    }

    fn lane(&self, lanes: &mut Vec<(PathBuf, Weak<Lane>)>, folder: &Path) -> Option<Arc<Lane>> {
        lanes.retain(|(_, lane)| lane.strong_count() != 0);
        if let Some(lane) = lanes
            .iter()
            .find(|(path, _)| path.as_path() == folder)
            .and_then(|(_, lane)| lane.upgrade())
        {
            return Some(lane);
        }
        if self.active.load(Ordering::Acquire) >= MAX_LEASES
            || self.workers.load(Ordering::Acquire) >= MAX_LEASES
        {
            return None;
        }
        self.workers.fetch_add(1, Ordering::AcqRel);
        let worker = WorkerPermit(Arc::clone(&self.workers));
        let (sender, receiver) = mpsc::sync_channel::<Job>(MAX_PER_DESTINATION + 1);
        std::thread::Builder::new()
            .name("download-destination-io".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let _worker = worker;
                for job in receiver {
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            })
            .ok()?;
        let lane = Arc::new(Lane {
            sender,
            active: Arc::new(AtomicUsize::new(0)),
            probe: Mutex::new(None),
        });
        lanes.push((folder.to_path_buf(), Arc::downgrade(&lane)));
        Some(lane)
    }

    fn permit(&self, lane: &Lane) -> Option<Arc<Permit>> {
        if self.active.load(Ordering::Acquire) >= MAX_LEASES
            || lane.active.load(Ordering::Acquire) >= MAX_PER_DESTINATION
        {
            return None;
        }
        self.active.fetch_add(1, Ordering::AcqRel);
        lane.active.fetch_add(1, Ordering::AcqRel);
        Some(Arc::new(Permit {
            total: Arc::clone(&self.active),
            destination: Arc::clone(&lane.active),
        }))
    }
}

struct WorkerPermit(Arc<AtomicUsize>);

impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn executor() -> &'static Executor {
    static EXECUTOR: OnceLock<Executor> = OnceLock::new();
    EXECUTOR.get_or_init(|| Executor::new(TIMEOUT))
}

pub fn acquire(folder: &Path) -> Option<Destination> {
    executor().acquire(folder)
}

#[cfg(any(windows, test, feature = "test-support"))]
pub(crate) fn cleanup_deadline() -> Deadline {
    Deadline(Instant::now() + TIMEOUT)
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_deadline() -> Deadline {
    cleanup_deadline()
}

impl Destination {
    pub fn operation(&self) -> Self {
        Self {
            lane: Arc::clone(&self.lane),
            permit: Arc::clone(&self.permit),
            timeout: self.timeout,
        }
    }

    pub fn run<T: Send + 'static>(
        self,
        work: impl FnOnce(Self, Deadline) -> io::Result<T> + Send + 'static,
        completed: impl FnOnce(io::Result<T>) + Send + 'static,
        late: impl FnOnce(T) + Send + 'static,
    ) -> bool {
        let deadline = Deadline(Instant::now() + self.timeout);
        let (sender, receiver) = mpsc::sync_channel(0);
        let completion = (Arc::clone(&self.lane), Arc::clone(&self.permit));
        if std::thread::Builder::new()
            .name("download-io-deadline".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let result =
                    receiver.recv_timeout(deadline.0.saturating_duration_since(Instant::now()));
                drop(receiver);
                completed(result.unwrap_or_else(|error| {
                    Err(match error {
                        mpsc::RecvTimeoutError::Timeout => timed_out(),
                        mpsc::RecvTimeoutError::Disconnected => {
                            io::Error::other("download destination I/O failed")
                        }
                    })
                }));
                drop(completion);
            })
            .is_err()
        {
            return false;
        }
        let lane = Arc::clone(&self.lane);
        let in_flight = (Arc::clone(&self.lane), Arc::clone(&self.permit));
        lane.sender
            .try_send(Box::new(move || {
                let result = deadline.check().and_then(|()| work(self, deadline));
                if let Err(undelivered) = sender.send(result)
                    && let Ok(value) = undelivered.0
                {
                    late(value);
                }
                drop(in_flight);
            }))
            .is_ok()
    }

    pub fn cleanup(self, work: impl FnOnce(Deadline) + Send + 'static) {
        let deadline = Deadline(Instant::now() + self.timeout);
        let lane = Arc::clone(&self.lane);
        let queued = lane.sender.try_send(Box::new(move || {
            work(deadline);
            drop(self);
        }));
        assert!(
            queued.is_ok(),
            "reserved destination cleanup slot unavailable"
        );
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn flush() {
    let deadline = Instant::now() + Duration::from_secs(10);
    while executor().active.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline, "destination I/O did not drain");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests;
