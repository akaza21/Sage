use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

pub(crate) mod downloads;
pub(crate) mod favicons;
pub(crate) mod store;
pub(crate) mod writer;

pub use downloads::{MAX_PERSISTED_DOWNLOADS, PersistedDownload};
pub use store::{
    Cursor, FrequentSite, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE, Visit, VisitPage,
};
pub use writer::{Write, Writer};

pub struct HistoryDb(Connection);

impl HistoryDb {
    pub fn open(path: &str) -> AppResult<Self> {
        store::open(path).map(Self).db()
    }

    pub fn apply(&mut self, writer: &mut Writer, batch: &[Write], now: i64) -> AppResult<()> {
        writer.apply(&mut self.0, batch, now).db()
    }

    pub fn page(&self, search: &str, before: Option<Cursor>, limit: u32) -> AppResult<VisitPage> {
        store::page(&self.0, search, before, limit).db()
    }

    pub fn highlights(
        &self,
        frequent_limit: u32,
        recent_limit: u32,
    ) -> AppResult<HistoryHighlights> {
        store::highlights(&self.0, frequent_limit, recent_limit).db()
    }

    pub fn remove(&self, ids: &[i64]) -> AppResult<usize> {
        store::remove(&self.0, ids).db()
    }

    pub fn remove_range(&self, from: i64, to: i64) -> AppResult<usize> {
        store::remove_range(&self.0, from, to).db()
    }

    pub fn list_favicons(&self) -> AppResult<Vec<(String, Vec<u8>)>> {
        favicons::list_favicons(&self.0).db()
    }

    pub fn remove_favicon(&self, origin: &str) -> AppResult<usize> {
        favicons::remove_favicon(&self.0, origin).db()
    }

    pub fn record_download(
        &mut self,
        file_name: &str,
        source_origin: &str,
        final_path: &str,
        total_bytes: u64,
        dangerous: bool,
        completed_at: i64,
    ) -> AppResult<i64> {
        downloads::record_download(
            &mut self.0,
            file_name,
            source_origin,
            final_path,
            total_bytes,
            dangerous,
            completed_at,
        )
        .db()
    }

    pub fn list_downloads(&self) -> AppResult<Vec<PersistedDownload>> {
        downloads::list_downloads(&self.0).db()
    }

    pub fn remove_download_by_id(&self, id: i64) -> AppResult<usize> {
        downloads::remove_download_by_id(&self.0, id).db()
    }

    pub fn clear_downloads(&self) -> AppResult<usize> {
        downloads::clear_downloads(&self.0).db()
    }
}
