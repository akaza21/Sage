use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    time::Duration,
};

pub(crate) use crate::error::BrowsingHistoryError;
use sage_workbench_store::{
    Cursor, HistoryDb, HistoryHighlights, HistoryWrite as Write, HistoryWriter as Writer,
    PersistedDownload, VisitPage,
};

pub const FILE_NAME: &str = "browsing-history.db";
const QUEUE: usize = 256;
const MAX_BATCH: usize = 64;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

type Reply<T> = SyncSender<Result<T, BrowsingHistoryError>>;

enum Request {
    Write(Write),
    Read(Read),
}

enum Read {
    Page {
        search: String,
        before: Option<Cursor>,
        limit: u32,
        reply: Reply<VisitPage>,
    },
    Highlights {
        frequent_limit: u32,
        recent_limit: u32,
        reply: Reply<HistoryHighlights>,
    },
    Remove {
        ids: Vec<i64>,
        reply: Reply<usize>,
    },
    RemoveRange {
        from: i64,
        to: i64,
        reply: Reply<usize>,
    },
    Favicons {
        reply: Reply<Vec<(String, Vec<u8>)>>,
    },
    RemoveFavicon {
        origin: String,
        reply: Reply<usize>,
    },
    RecordDownload {
        row: PersistedDownload,
        reply: Reply<i64>,
    },
    ListDownloads {
        reply: Reply<Vec<PersistedDownload>>,
    },
    RemoveDownloadByPath {
        final_path: String,
        reply: Reply<usize>,
    },
    ClearDownloads {
        reply: Reply<usize>,
    },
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
        self.ask(|reply| Read::Favicons { reply })
    }

    pub fn remove_favicon(&self, origin: &str) -> Result<usize, BrowsingHistoryError> {
        let origin = origin.to_owned();
        self.ask(|reply| Read::RemoveFavicon { origin, reply })
    }

    pub fn record_download(&self, mut row: PersistedDownload) -> Result<i64, BrowsingHistoryError> {
        if row.completed_at <= 0 {
            row.completed_at = now_ms();
        }
        self.ask(|reply| Read::RecordDownload { row, reply })
    }

    pub fn list_downloads(&self) -> Result<Vec<PersistedDownload>, BrowsingHistoryError> {
        self.ask(|reply| Read::ListDownloads { reply })
    }

    pub fn remove_download_by_path(&self, final_path: &str) -> Result<usize, BrowsingHistoryError> {
        let final_path = final_path.to_owned();
        self.ask(|reply| Read::RemoveDownloadByPath { final_path, reply })
    }

    pub fn clear_downloads(&self) -> Result<usize, BrowsingHistoryError> {
        self.ask(|reply| Read::ClearDownloads { reply })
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
        self.ask(|reply| Read::Page {
            search,
            before,
            limit,
            reply,
        })
    }

    pub fn highlights(
        &self,
        frequent_limit: u32,
        recent_limit: u32,
    ) -> Result<HistoryHighlights, BrowsingHistoryError> {
        self.ask(|reply| Read::Highlights {
            frequent_limit,
            recent_limit,
            reply,
        })
    }

    pub fn remove(&self, ids: Vec<i64>) -> Result<usize, BrowsingHistoryError> {
        self.ask(|reply| Read::Remove { ids, reply })
    }

    pub fn remove_range(&self, from: i64, to: i64) -> Result<usize, BrowsingHistoryError> {
        self.ask(|reply| Read::RemoveRange { from, to, reply })
    }

    pub fn clear(&self) -> Result<usize, BrowsingHistoryError> {
        self.remove_range(i64::MIN, i64::MAX)
    }

    fn ask<T>(&self, request: impl FnOnce(Reply<T>) -> Read) -> Result<T, BrowsingHistoryError> {
        let shared = self.0.as_ref().ok_or(BrowsingHistoryError::Unavailable)?;
        let (reply, answer) = sync_channel(1);
        shared
            .queue()
            .send(Request::Read(request(reply)))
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
                .spawn(move || run(&path, &receiver))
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

fn run(path: &std::path::Path, receiver: &Receiver<Request>) {
    let mut connection: Option<HistoryDb> = None;
    let mut writer = Writer::default();
    let mut writes = Vec::with_capacity(MAX_BATCH);
    loop {
        let received = if connection.is_some() {
            receiver.recv_timeout(IDLE_TIMEOUT)
        } else {
            receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let first = match received {
            Ok(first) => first,
            Err(RecvTimeoutError::Timeout) => {
                connection = None;
                writes = Vec::new();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut next = Some(first);
        while let Some(request) = next.take() {
            match request {
                Request::Write(write) => {
                    writes.push(write);
                    if writes.len() < MAX_BATCH {
                        next = receiver.try_recv().ok();
                    }
                }
                Request::Read(read) => {
                    flush(path, &mut connection, &mut writer, &mut writes);
                    answer(path, &mut connection, read);
                }
            }
        }
        flush(path, &mut connection, &mut writer, &mut writes);
    }
}

fn connect<'a>(
    path: &std::path::Path,
    connection: &'a mut Option<HistoryDb>,
) -> Result<&'a mut HistoryDb, BrowsingHistoryError> {
    if connection.is_none() {
        let opened = path
            .to_str()
            .ok_or_else(|| "browsing history path is not UTF-8".to_owned())
            .and_then(|path| HistoryDb::open(path).map_err(|error| error.to_string()));
        match opened {
            Ok(opened) => *connection = Some(opened),
            Err(error) => {
                tracing::warn!("browsing history could not open: {error}");
                return Err(BrowsingHistoryError::Unavailable);
            }
        }
    }
    connection.as_mut().ok_or(BrowsingHistoryError::Unavailable)
}

fn flush(
    path: &std::path::Path,
    connection: &mut Option<HistoryDb>,
    writer: &mut Writer,
    writes: &mut Vec<Write>,
) {
    if writes.is_empty() {
        return;
    }
    let result = connect(path, connection).and_then(|connection| {
        connection
            .apply(writer, writes, now_ms())
            .map_err(|error| BrowsingHistoryError::Database(error.to_string()))
    });
    if let Err(error) = result {
        writer.invalidate_visits(writes);
        tracing::warn!("browsing history write failed: {error}");
    }
    writes.clear();
}

fn answer(path: &std::path::Path, connection: &mut Option<HistoryDb>, read: Read) {
    let opened = connect(path, connection);
    let failed =
        |error: sage_core::error::AppError| BrowsingHistoryError::Database(error.to_string());
    match read {
        Read::Page {
            search,
            before,
            limit,
            reply,
        } => {
            let _ = reply
                .send(opened.and_then(|connection| {
                    connection.page(&search, before, limit).map_err(failed)
                }));
        }
        Read::Highlights {
            frequent_limit,
            recent_limit,
            reply,
        } => {
            let _ = reply.send(opened.and_then(|connection| {
                connection
                    .highlights(frequent_limit, recent_limit)
                    .map_err(failed)
            }));
        }
        Read::Remove { ids, reply } => {
            let _ =
                reply.send(opened.and_then(|connection| connection.remove(&ids).map_err(failed)));
        }
        Read::RemoveRange { from, to, reply } => {
            let _ = reply.send(
                opened.and_then(|connection| connection.remove_range(from, to).map_err(failed)),
            );
        }
        Read::Favicons { reply } => {
            let _ = reply
                .send(opened.and_then(|connection| connection.list_favicons().map_err(failed)));
        }
        Read::RemoveFavicon { origin, reply } => {
            let _ = reply.send(
                opened.and_then(|connection| connection.remove_favicon(&origin).map_err(failed)),
            );
        }
        Read::RecordDownload { row, reply } => {
            let _ = reply.send(opened.and_then(|c| {
                c.record_download(
                    &row.file_name,
                    &row.source_origin,
                    &row.final_path,
                    row.total_bytes,
                    row.dangerous,
                    row.completed_at,
                )
                .map_err(failed)
            }));
        }
        Read::ListDownloads { reply } => {
            let _ = reply
                .send(opened.and_then(|connection| connection.list_downloads().map_err(failed)));
        }
        Read::RemoveDownloadByPath { final_path, reply } => {
            let _ = reply.send(opened.and_then(|connection| {
                connection
                    .remove_download_by_path(&final_path)
                    .map_err(failed)
            }));
        }
        Read::ClearDownloads { reply } => {
            let _ = reply
                .send(opened.and_then(|connection| connection.clear_downloads().map_err(failed)));
        }
    }
}
