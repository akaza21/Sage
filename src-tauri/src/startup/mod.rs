mod setup;
mod window;

#[cfg(any(debug_assertions, feature = "diagnostics"))]
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

#[cfg(any(debug_assertions, feature = "diagnostics"))]
fn initialize_tracing() {
    let sage_targets = tracing_subscriber::filter::filter_fn(is_sage_target);
    let formatter = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_filter(sage_targets);
    let _ = tracing_subscriber::registry().with(formatter).try_init();
}

#[cfg(any(
    debug_assertions,
    feature = "diagnostics",
    all(test, feature = "acp-fixture")
))]
fn is_sage_target(metadata: &tracing::Metadata<'_>) -> bool {
    let target = metadata.target();
    target == "sage_lib" || target.starts_with("sage_")
}

#[cfg(not(any(debug_assertions, feature = "diagnostics")))]
fn initialize_tracing() {}

pub(crate) fn share_async_runtime() {
    tauri::async_runtime::set(sage_core::rt::handle().clone());
}

pub fn run() {
    initialize_tracing();
    crate::launch_trace::init();
    share_async_runtime();
    tauri::async_runtime::spawn_blocking(
        sage_acp_core::redaction::text::home::load_folders_beside_home,
    );

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(crate::notifications::init())
        .plugin(crate::window::memory::init())
        .plugin(crate::window::viewport::init())
        .setup(setup::setup_app)
        .invoke_handler(crate::commands::ipc::handle_main_invoke)
        .build(tauri::generate_context!())
        .expect("failed to build Sage")
        .run(crate::app_run_events::handle_run_event);
}
