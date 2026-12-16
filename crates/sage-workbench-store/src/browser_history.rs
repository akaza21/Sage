use rusqlite::Connection;
use sage_core::error::{AppError, DatabaseError};

pub(crate) mod downloads;
pub(crate) mod favicons;
pub(crate) mod store;
pub(crate) mod writer;

pub use downloads::{MAX_PERSISTED_DOWNLOADS, PersistedDownload};
pub use store::{
    Cursor, FrequentSite, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE, MAX_REMOVE,
    MAX_SEARCH_CHARS, Visit, VisitPage,
};
pub use writer::{Write, Writer};

pub struct HistoryDb(Connection);

impl HistoryDb {
    pub fn open(path: &str) -> Result<Self, AppError> {
        store::open(path)
            .map(Self)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn apply(
        &mut self,
        writer: &mut Writer,
        batch: &[Write],
        now: i64,
    ) -> Result<(), AppError> {
        writer
            .apply(&mut self.0, batch, now)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn page(
        &self,
        search: &str,
        before: Option<Cursor>,
        limit: u32,
    ) -> Result<VisitPage, AppError> {
        store::page(&self.0, search, before, limit)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn highlights(
        &self,
        frequent_limit: u32,
        recent_limit: u32,
    ) -> Result<HistoryHighlights, AppError> {
        store::highlights(&self.0, frequent_limit, recent_limit)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn remove(&self, ids: &[i64]) -> Result<usize, AppError> {
        store::remove(&self.0, ids).map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn remove_range(&self, from: i64, to: i64) -> Result<usize, AppError> {
        store::remove_range(&self.0, from, to)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn list_favicons(&self) -> Result<Vec<(String, Vec<u8>)>, AppError> {
        favicons::list_favicons(&self.0)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn remove_favicon(&self, origin: &str) -> Result<usize, AppError> {
        favicons::remove_favicon(&self.0, origin)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn record_download(
        &mut self,
        file_name: &str,
        source_origin: &str,
        final_path: &str,
        total_bytes: u64,
        dangerous: bool,
        completed_at: i64,
    ) -> Result<i64, AppError> {
        downloads::record_download(
            &mut self.0,
            file_name,
            source_origin,
            final_path,
            total_bytes,
            dangerous,
            completed_at,
        )
        .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn list_downloads(&self) -> Result<Vec<PersistedDownload>, AppError> {
        downloads::list_downloads(&self.0)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn remove_download_by_path(&self, final_path: &str) -> Result<usize, AppError> {
        downloads::remove_download_by_path(&self.0, final_path)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }

    pub fn clear_downloads(&self) -> Result<usize, AppError> {
        downloads::clear_downloads(&self.0)
            .map_err(|error| AppError::Database(DatabaseError::new(error)))
    }
}
