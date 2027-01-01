//! Shell-level core primitives shared across workbench views (keybindings, shortcuts, tray,
//! single-instance, close guard, window placement, splitters, search text, overview git model).

pub mod chat_search_text;
pub mod close_guard;
pub mod command_list;
pub mod keybindings;
pub mod overview_git_model;
pub mod shortcuts;
pub mod single_instance;
pub mod splitter;
pub mod tray;
pub mod window_placement;
