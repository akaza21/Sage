pub mod acp;
mod app_run_events;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "the in-app browser runtime is WebView2-only")
)]
mod browser;
mod chat;
mod commands;
mod data_cleanup;
mod data_cleanup_stale;
mod database;
#[cfg(all(feature = "browser-bridge", debug_assertions))]
mod dev_bridge;
#[cfg(all(feature = "browser-bridge", not(debug_assertions)))]
compile_error!("browser-bridge is available only in debug builds");
#[cfg(all(feature = "browser-bridge", feature = "custom-protocol"))]
compile_error!("browser-bridge cannot be included in desktop bundles");
mod editor;
mod editor_runtime;
mod harness_discovery;
mod harnesses;
mod helper_entrypoints;
mod launch_profile;
mod launch_trace;
mod native_session_import;
mod notifications;
mod preview_lifecycle;
mod private_chat;
mod profile_handoff;
mod profile_lock;
#[cfg(test)]
use sage_acp_store::project_migration;
#[cfg(test)]
mod project_migration_tests;
mod project_registry;
mod repository_mutation_common;
mod session_events;
mod settings_store;
mod side_chat;
mod side_chat_storage;
mod startup;
mod startup_prep;
mod startup_refusal;
mod state;
pub mod user_terminal;
mod voice_input;
mod window;
mod workbench;
#[cfg(test)]
use workbench::persistence as workbench_persistence;

#[cfg(all(feature = "native-lane", not(all(windows, debug_assertions))))]
compile_error!("the native-lane feature boots WebView2 and is for Windows debug builds only");
#[cfg(all(windows, feature = "native-lane"))]
#[doc(hidden)]
pub use browser::native_lane;

pub use helper_entrypoints::{
    run_agents_mcp_helper_if_requested, run_browser_mcp_helper_if_requested,
    run_voice_worker_if_requested, run_workspace_search_helper_if_requested,
};
pub use startup::run;
