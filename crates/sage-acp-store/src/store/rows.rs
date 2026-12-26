use rusqlite::{Connection, OptionalExtension, Params, Result, Row};

/// A value read from the first columns of a row.
pub(crate) trait FromRow: Sized {
    fn from_row(row: &Row<'_>) -> Result<Self>;
}

macro_rules! columns {
    ($($column:ty),+ $(,)?) => {
        $(impl FromRow for $column {
            fn from_row(row: &Row<'_>) -> Result<Self> {
                row.get(0)
            }
        })+
    };
}

columns!(
    bool,
    u32,
    i64,
    String,
    Option<bool>,
    Option<i64>,
    Option<String>
);

macro_rules! tuples {
    ($($name:ident)+) => {
        impl<$($name: rusqlite::types::FromSql),+> FromRow for ($($name,)+) {
            fn from_row(row: &Row<'_>) -> Result<Self> {
                row.try_into()
            }
        }
    };
}

tuples!(A B);
tuples!(A B C);
tuples!(A B C D);
tuples!(A B C D E);
tuples!(A B C D E F);
tuples!(A B C D E F G);
tuples!(A B C D E F G H);
tuples!(A B C D E F G H I);
tuples!(A B C D E F G H I J);

/// A struct whose fields are the first columns of a row, in order.
macro_rules! row {
    ($(#[$meta:meta])* $vis:vis struct $name:ident { $($field_vis:vis $field:ident: $type:ty),+ $(,)? }) => {
        $(#[$meta])*
        $vis struct $name { $($field_vis $field: $type),+ }

        impl $crate::store::rows::FromRow for $name {
            fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
                let [$($field),+] = std::array::from_fn(|column| column);
                Ok(Self { $($field: row.get($field)?),+ })
            }
        }
    };
}
pub(crate) use row;

/// Reads whole rows. `one` and `maybe` stop after the first row, so they must not run a write.
pub(crate) trait Rows {
    fn one<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<T>;
    fn maybe<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>>;
    fn rows<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>>;
    fn cached_maybe<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>>;
    fn cached_rows<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>>;
}

impl Rows for Connection {
    fn one<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<T> {
        self.query_row(sql, params, T::from_row)
    }

    fn maybe<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>> {
        self.one(sql, params).optional()
    }

    fn rows<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>> {
        self.prepare(sql)?.query_map(params, T::from_row)?.collect()
    }

    fn cached_maybe<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>> {
        self.prepare_cached(sql)?
            .query_row(params, T::from_row)
            .optional()
    }

    fn cached_rows<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>> {
        self.prepare_cached(sql)?
            .query_map(params, T::from_row)?
            .collect()
    }
}
