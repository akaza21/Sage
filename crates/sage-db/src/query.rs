use rusqlite::{Connection, OptionalExtension, Params, Result, Row};
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;

pub trait Query {
    fn run(&self, sql: &str, params: impl Params) -> AppResult<usize>;

    fn script(&self, sql: &str) -> AppResult<()>;

    fn one<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> AppResult<T>;

    fn maybe<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> AppResult<Option<T>>;

    fn rows<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnMut(&Row<'_>) -> Result<T>,
    ) -> AppResult<Vec<T>>;
}

impl Query for Connection {
    fn run(&self, sql: &str, params: impl Params) -> AppResult<usize> {
        self.execute(sql, params).db()
    }

    fn script(&self, sql: &str) -> AppResult<()> {
        self.execute_batch(sql).db()
    }

    fn one<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> AppResult<T> {
        self.query_row(sql, params, read).db()
    }

    fn maybe<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> AppResult<Option<T>> {
        self.query_row(sql, params, read).optional().db()
    }

    fn rows<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnMut(&Row<'_>) -> Result<T>,
    ) -> AppResult<Vec<T>> {
        self.prepare(sql)
            .and_then(|mut statement| statement.query_map(params, read)?.collect())
            .db()
    }
}
