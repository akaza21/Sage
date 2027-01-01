//! Sage GPU-native desktop workbench (`gpui` + `gpui-component`).
//!
//! Seams:
//! - `runtime`: BackendRuntime wrapping all pure-Rust `crates/*`
//! - `theme`: Sage Dark & Light mineral-sage design tokens
//! - `state`: Reactive `WorkbenchState` GPUI Entity (`sage-ui-model` backed)
//! - `shell`: Root window, custom TitleBar (Surface/Agent/Editor switch), overlays
//! - `surface`: Rail and page router for Now, Threads, Projects, Recents, and Apps
//! - `agent`: Project/Chat sidebar, 1-2 split Chat panes, Composer, Changes/Preview right pane
//! - `editor`: Explorer/Search/Git side bar, File/Diff/Settings tabs, Review popover
//! - `terminal`: Pure-Rust `alacritty_terminal` + `sage-terminal` PTY dock
//! - `browser`: Cross-platform Preview & Pinned Web Apps pane (`sage-browser`)
//! - `settings`: Unified Settings (Appearance, Harnesses, Voice, Resources, Browser)
//! - `ui`: Shared controls, accessible icon buttons, and the toast helper

pub mod agent;
pub mod back_button;
pub mod browser;
pub mod chips;
pub mod editor;
pub mod file_actions;
pub mod file_icons;
#[cfg(target_os = "linux")]
pub mod linux_display;
pub mod loading;
pub mod logging;
pub mod mermaid;
pub mod native_dialog;
pub mod platform;
pub mod popover;
pub mod requests;
pub mod runtime;
pub mod settings;
pub mod shell;
pub mod state;
pub mod surface;
pub mod terminal;
pub mod theme;
pub mod theme_icons;
pub mod ui;
pub mod updater;
pub mod widgets;
