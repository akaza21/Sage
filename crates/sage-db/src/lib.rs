//! Sage's SQLite database: the shared write connection, the chat search
//! reader, pinned snapshot readers and the physical storage limits that gate
//! every write. `error` turns rusqlite errors into `AppError::Database`.
//!
//! Invariant: no Tauri, no `AppState` and no feature logic. The schema
//! migration and the startup recovery steps run in the app, which hands this
//! crate a migrated connection; tables belong to the modules that use them.

pub mod artifacts;
pub mod chat_search_index;
pub mod columns;
mod connections;
pub mod database;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
mod database_guards;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub mod error;
#[cfg(not(any(test, feature = "store-sql", feature = "test-support")))]
#[expect(unreachable_pub, reason = "pub under store-sql or test-support")]
pub(crate) mod error;
#[cfg_attr(
    not(any(test, feature = "store-sql", feature = "test-support")),
    expect(dead_code, reason = "used under store-sql or test-support")
)]
pub mod physical_storage;
pub mod provider_usage;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub mod query;
#[cfg(not(any(test, feature = "store-sql", feature = "test-support")))]
#[expect(unreachable_pub, reason = "pub under store-sql or test-support")]
pub(crate) mod query;
mod read_pool;

#[cfg(any(test, feature = "test-support"))]
pub use rusqlite;
