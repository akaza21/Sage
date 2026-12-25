use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, Params, Result, Row};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Serialize, de::DeserializeOwned};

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

pub(super) struct Named<T>(pub T);

impl<T: Serialize> ToSql for Named<T> {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
        match serde_json::to_value(&self.0) {
            Ok(serde_json::Value::String(name)) => Ok(name.into()),
            _ => Err(rusqlite::Error::ToSqlConversionFailure(
                "the choice has no name".into(),
            )),
        }
    }
}

impl<T: DeserializeOwned + Default> FromSql for Named<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let name = serde_json::Value::from(value.as_str()?);
        Ok(Self(serde_json::from_value(name).unwrap_or_default()))
    }
}
