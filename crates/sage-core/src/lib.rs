//! Foundation shared by every Sage crate: the application error type, the
//! process's async runtime, blocking work from async code, wall-clock time,
//! the chosen profile folder, Win32 path spelling, JSON size counting and the numeric limit ledger.
//!
//! Invariant: this crate depends on no other Sage crate and never on Tauri or
//! a webview. `rt` holds the app's shared Tokio runtime, which the app hands to
//! Tauri at startup.

pub mod artifacts;
pub mod artifacts_media;
pub mod blocking;
pub mod bounded_read;
pub mod browser_url;
pub mod encoded_len;
pub mod error;
pub mod files;
pub mod limits;
pub mod perf_trace;
pub mod profile_dir;
pub mod rt;
pub mod sync;
pub mod text;
pub mod text_enum;
pub mod time;
pub mod widget_spec;
pub mod win32_path;
