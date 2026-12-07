//! Sage's SQLite database: the shared write connection, the chat search
//! reader, pinned snapshot readers and the physical storage limits that gate
//! every write. `error` turns rusqlite errors into `AppError::Database`;
//! `files` opens and removes the files kept beside the database without
//! following links.
//!
//! Invariant: no Tauri, no `AppState` and no feature logic. The schema
//! migration and the startup recovery steps run in the app, which hands this
//! crate a migrated connection; tables belong to the modules that use them.

pub mod artifacts;
pub mod chat_search_index;
pub mod database;
pub mod error;
pub mod files;
pub mod physical_storage;
pub mod provider_usage;

#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use rusqlite;
pub use rusqlite::Connection;
