use rusqlite::{Connection, Params, Result, Row};
use sage_core::error::AppResult;
use sage_db::query::Query;

pub(super) struct SingleRow {
    pub table: &'static str,
    pub columns: &'static [&'static str],
}

impl SingleRow {
    pub(super) fn read<T>(
        &self,
        connection: &Connection,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> AppResult<Option<T>> {
        let (table, columns) = (self.table, self.columns.join(", "));
        let sql = format!("SELECT {columns} FROM {table} WHERE singleton = 1");
        connection.maybe(&sql, [], read)
    }

    pub(super) fn save(&self, connection: &Connection, values: impl Params) -> AppResult<()> {
        let each = |write: fn(usize, &str) -> String| {
            let columns = self.columns.iter().enumerate();
            let written: Vec<_> = columns.map(|(at, column)| write(at + 1, column)).collect();
            written.join(", ")
        };
        let sql = format!(
            "INSERT INTO {}(singleton, {}) VALUES (1, {}) ON CONFLICT(singleton) DO UPDATE SET {}",
            self.table,
            self.columns.join(", "),
            each(|number, _| format!("?{number}")),
            each(|_, column| format!("{column} = excluded.{column}")),
        );
        connection.run(&sql, values)?;
        Ok(())
    }
}
