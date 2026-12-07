//! Invariant: only ever a `[dev-dependencies]` entry, so nothing here reaches
//! a shipped binary; it never depends on Tauri or a webview.

#[cfg(windows)]
pub mod console_window_fixture;
pub mod factories;
pub mod temp_dir;
pub use temp_dir::TestTempDir;
pub mod test_diagnostics;
pub mod test_executable;
pub mod test_paths;
pub mod test_wait;
