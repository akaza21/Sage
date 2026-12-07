use rusqlite::Connection;

pub mod store;
pub mod writer;

pub use store::{
    Cursor, FrequentSite, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE, MAX_REMOVE,
    MAX_SEARCH_CHARS, Visit, VisitPage,
};
pub use writer::{Write, Writer};

pub struct HistoryDb(Connection);

impl HistoryDb {
    pub fn open(path: &str) -> Result<Self, String> {
        store::open(path)
            .map(Self)
            .map_err(|error| error.to_string())
    }

    pub fn apply(&mut self, writer: &mut Writer, batch: &[Write], now: i64) -> Result<(), String> {
        writer
            .apply(&mut self.0, batch, now)
            .map_err(|error| error.to_string())
    }

    pub fn page(
        &self,
        search: &str,
        before: Option<Cursor>,
        limit: u32,
    ) -> Result<VisitPage, String> {
        store::page(&self.0, search, before, limit).map_err(|error| error.to_string())
    }

    pub fn highlights(
        &self,
        frequent_limit: u32,
        recent_limit: u32,
    ) -> Result<HistoryHighlights, String> {
        store::highlights(&self.0, frequent_limit, recent_limit).map_err(|error| error.to_string())
    }

    pub fn remove(&self, ids: &[i64]) -> Result<usize, String> {
        store::remove(&self.0, ids).map_err(|error| error.to_string())
    }

    pub fn remove_range(&self, from: i64, to: i64) -> Result<usize, String> {
        store::remove_range(&self.0, from, to).map_err(|error| error.to_string())
    }
}
