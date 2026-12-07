pub mod browser_credentials;
pub mod browser_history;
pub mod browser_pinned_apps;
pub mod chat;
pub mod chat_queries;
pub mod chat_queue;
pub mod data_cleanup;
pub mod data_cleanup_stale;
pub mod delegation;
pub mod editor_persistence;
pub mod file_operations;
pub mod image_artifacts;
pub mod native_session_import;
pub mod notifications;
pub mod private_chat;
pub mod project_registry;
pub mod session_events;
pub mod settings_store;
pub mod side_chat_storage;
pub mod workbench;

#[cfg(test)]
pub(crate) mod test_db;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
