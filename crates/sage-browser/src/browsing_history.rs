use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    time::Duration,
};

pub(crate) use crate::error::BrowsingHistoryError;
use sage_core::error::{AppError, AppResult};
use sage_workbench_store::{
    Cursor, HistoryDb, HistoryHighlights, HistoryWrite as Write, HistoryWriter as Writer,
    PersistedDownload, VisitPage,
};

pub const FILE_NAME: &str = "browsing-history.db";
const QUEUE: usize = 256;
const MAX_BATCH: usize = 64;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

type Answer = Box<dyn FnOnce(Result<&mut HistoryDb, BrowsingHistoryError>) + Send>;

enum Request {
    Write(Write),
    Read(Answer),
}

struct Shared {
    path: PathBuf,
    queue: OnceLock<SyncSender<Request>>,
    dropped: AtomicU64,
    stopped: AtomicBool,
}

#[derive(Clone, Default)]
pub struct BrowsingHistory(Option<Arc<Shared>>);

impl BrowsingHistory {
    pub fn open(path: PathBuf) -> Self {
        Self(Some(Arc::new(Shared {
            path,
            queue: OnceLock::new(),
            dropped: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
        })))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> Self {
        Self::open(PathBuf::from(":memory:"))
    }

    pub fn record_visit(&self, tab: &str, url: &str, title: Option<&str>) -> bool {
        self.record(tab, url, title, false)
    }

    pub fn record_same_document(&self, tab: &str, url: &str, title: Option<&str>) -> bool {
        self.record(tab, url, title, true)
    }

    fn record(&self, tab: &str, url: &str, title: Option<&str>, same_document: bool) -> bool {
        self.write(Write::Visit {
            tab: tab.to_owned(),
            url: url.to_owned(),
            title: title.map(str::to_owned),
            visited_at: now_ms(),
            same_document,
        })
    }

    pub fn record_title(&self, tab: &str, title: &str) {
        self.write(Write::Title {
            tab: tab.to_owned(),
            title: title.to_owned(),
        });
    }

    pub fn record_favicon(&self, origin: &str, png: &[u8]) -> bool {
        if crate::favicon::admit_favicon_png(png).is_none() {
            return false;
        }
        self.write(Write::Favicon {
            origin: origin.to_owned(),
            png: png.to_vec(),
            updated_at: now_ms(),
        })
    }

    pub fn load_favicons(&self) -> Result<Vec<(String, Vec<u8>)>, BrowsingHistoryError> {
        self.ask(|history| history.list_favicons())
    }

    pub fn remove_favicon(&self, origin: &str) -> Result<usize, BrowsingHistoryError> {
        let origin = origin.to_owned();
        self.ask(move |history| history.remove_favicon(&origin))
    }

    pub fn record_download(&self, mut row: PersistedDownload) -> Result<i64, BrowsingHistoryError> {
        if row.completed_at <= 0 {
            row.completed_at = now_ms();
        }
        self.ask(move |history| {
            history.record_download(
                &row.file_name,
                &row.source_origin,
                &row.final_path,
                row.total_bytes,
                row.dangerous,
                row.completed_at,
            )
        })
    }

    pub fn list_downloads(&self) -> Result<Vec<PersistedDownload>, BrowsingHistoryError> {
        self.ask(|history| history.list_downloads())
    }

    pub fn remove_download_by_id(&self, id: i64) -> Result<usize, BrowsingHistoryError> {
        self.ask(move |history| history.remove_download_by_id(id))
    }

    pub fn clear_downloads(&self) -> Result<usize, BrowsingHistoryError> {
        self.ask(|history| history.clear_downloads())
    }

    fn write(&self, write: Write) -> bool {
        let Some(shared) = &self.0 else {
            return false;
        };
        match shared.queue().try_send(Request::Write(write)) {
            Ok(()) => return true,
            Err(TrySendError::Full(_)) => {
                let dropped = shared.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                if dropped.is_power_of_two() {
                    tracing::warn!("browsing history queue full; {dropped} writes dropped");
                }
            }
            Err(TrySendError::Disconnected(_)) => {
                if !shared.stopped.swap(true, Ordering::Relaxed) {
                    tracing::warn!("browsing history worker stopped; visits are not recorded");
                }
            }
        }
        false
    }

    pub fn page(
        &self,
        search: String,
        before: Option<Cursor>,
        limit: u32,
    ) -> Result<VisitPage, BrowsingHistoryError> {
        self.ask(move |history| history.page(&search, before, limit))
    }

    pub fn highlights(
        &self,
        frequent_limit: u32,
        recent_limit: u32,
    ) -> Result<HistoryHighlights, BrowsingHistoryError> {
        self.ask(move |history| history.highlights(frequent_limit, recent_limit))
    }

    pub fn remove(&self, ids: Vec<i64>) -> Result<usize, BrowsingHistoryError> {
        self.ask(move |history| history.remove(&ids))
    }

    pub fn remove_range(&self, from: i64, to: i64) -> Result<usize, BrowsingHistoryError> {
        self.ask(move |history| history.remove_range(from, to))
    }

    pub fn clear(&self) -> Result<usize, BrowsingHistoryError> {
        self.remove_range(i64::MIN, i64::MAX)
    }

    fn ask<T: Send + 'static>(
        &self,
        read: impl FnOnce(&mut HistoryDb) -> AppResult<T> + Send + 'static,
    ) -> Result<T, BrowsingHistoryError> {
        let shared = self.0.as_ref().ok_or(BrowsingHistoryError::Unavailable)?;
        let (reply, answer) = sync_channel(1);
        let request = move |opened: Result<&mut HistoryDb, BrowsingHistoryError>| {
            let _ = reply.send(opened.and_then(|history| read(history).map_err(database_error)));
        };
        shared
            .queue()
            .send(Request::Read(Box::new(request)))
            .map_err(|_| BrowsingHistoryError::Unavailable)?;
        answer
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => BrowsingHistoryError::TimedOut,
                RecvTimeoutError::Disconnected => BrowsingHistoryError::Unavailable,
            })?
    }
}

impl Shared {
    fn queue(&self) -> &SyncSender<Request> {
        self.queue.get_or_init(|| {
            let (sender, receiver) = sync_channel(QUEUE);
            let path = self.path.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("sage-browsing-history".into())
                .spawn(move || Worker::new(path).run(&receiver))
            {
                tracing::warn!("browsing history worker failed to start: {error}");
            }
            sender
        })
    }
}

fn now_ms() -> i64 {
    sage_core::time::now_millis()
}

fn database_error(error: AppError) -> BrowsingHistoryError {
    BrowsingHistoryError::Database(error.to_string())
}

struct Worker {
    path: PathBuf,
    connection: Option<HistoryDb>,
    writer: Writer,
    writes: Vec<Write>,
}

impl Worker {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            connection: None,
            writer: Writer::default(),
            writes: Vec::with_capacity(MAX_BATCH),
        }
    }

    fn run(mut self, receiver: &Receiver<Request>) {
        loop {
            let received = if self.connection.is_some() {
                receiver.recv_timeout(IDLE_TIMEOUT)
            } else {
                receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let mut next = match received {
                Ok(first) => Some(first),
                Err(RecvTimeoutError::Timeout) => {
                    self.connection = None;
                    self.writes = Vec::new();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            while let Some(request) = next.take() {
                match request {
                    Request::Write(write) => {
                        self.writes.push(write);
                        if self.writes.len() < MAX_BATCH {
                            next = receiver.try_recv().ok();
                        }
                    }
                    Request::Read(answer) => {
                        self.flush();
                        answer(connect(&self.path, &mut self.connection));
                    }
                }
            }
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.writes.is_empty() {
            return;
        }
        let result = connect(&self.path, &mut self.connection).and_then(|connection| {
            connection
                .apply(&mut self.writer, &self.writes, now_ms())
                .map_err(database_error)
        });
        if let Err(error) = result {
            self.writer.invalidate_visits(&self.writes);
            tracing::warn!("browsing history write failed: {error}");
        }
        self.writes.clear();
    }
}

fn connect<'a>(
    path: &Path,
    connection: &'a mut Option<HistoryDb>,
) -> Result<&'a mut HistoryDb, BrowsingHistoryError> {
    if let Some(open) = connection {
        return Ok(open);
    }
    let opened = path
        .to_str()
        .ok_or_else(|| "browsing history path is not UTF-8".to_owned())
        .and_then(|path| HistoryDb::open(path).map_err(|error| error.to_string()))
        .map_err(|error| {
            tracing::warn!("browsing history could not open: {error}");
            BrowsingHistoryError::Unavailable
        })?;
    Ok(connection.insert(opened))
}
