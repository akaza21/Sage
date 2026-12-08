mod setup;
mod window;

use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

fn initialize_tracing() {
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(crate::app_log::make_writer)
        .with_filter(tracing_subscriber::filter::filter_fn(is_sage_target));
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    {
        let stderr_layer = tracing_subscriber::fmt::layer()
            .with_target(false)
            .with_filter(tracing_subscriber::filter::filter_fn(is_sage_target));
        let _ = tracing_subscriber::registry()
            .with(file_layer)
            .with(stderr_layer)
            .try_init();
    }
    #[cfg(not(any(debug_assertions, feature = "diagnostics")))]
    {
        let _ = tracing_subscriber::registry().with(file_layer).try_init();
    }
}

fn is_sage_target(metadata: &tracing::Metadata<'_>) -> bool {
    let target = metadata.target();
    target.starts_with("sage_") || target == "sage"
}

pub(crate) fn share_async_runtime() {
    tauri::async_runtime::set(sage_core::rt::handle().clone());
}

pub fn run() {
    initialize_tracing();
    crate::launch_trace::init();
    share_async_runtime();
    tauri::async_runtime::spawn_blocking(sage_acp_core::load_folders_beside_home);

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
