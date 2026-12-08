use std::sync::Arc;

use tauri::{Manager, webview::PageLoadEvent};
use tracing::{info, warn};

use crate::{browser, launch_profile::LaunchProfile, launch_trace, state::AppState, window};

pub(super) fn build_main_window(
    app: &tauri::App,
    profile: &LaunchProfile,
) -> Result<(), Box<dyn std::error::Error>> {
    let main_window_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|config| config.label == "main")
        .cloned()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Tauri config is missing the main window",
            )
        })?;
    let renderer_recreation = Arc::new(crate::acp::RendererRecreationReloadLifecycle::default());
    #[cfg(all(feature = "browser-bridge", debug_assertions))]
    let main_window_config = {
        let mut config = main_window_config;
        config.url = tauri::WebviewUrl::External(crate::dev_bridge::host_url(app.handle())?);
        config
    };
    let renderer_recreation_app = app.handle().clone();
    let main_window = tauri::WebviewWindowBuilder::from_config(app.handle(), &main_window_config)?
        .on_page_load(move |window, payload| match payload.event() {
            PageLoadEvent::Started => {
                launch_trace::mark(launch_trace::LaunchMilestone::NavigationStart);
                let start =
                    renderer_recreation.begin_start(&renderer_recreation_app.state::<AppState>());
                let lifecycle = Arc::clone(&renderer_recreation);
                let app = renderer_recreation_app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    lifecycle.capture_start(&app.state::<AppState>(), start);
                });
            }
            PageLoadEvent::Finished => {
                let lifecycle = Arc::clone(&renderer_recreation);
                let app = renderer_recreation_app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let state = app.state::<AppState>();
                    if let Some(result) = lifecycle.pair_admitted_finish(&state, &window) {
                        match result {
                            Ok(()) => info!("ACP renderer recreation pairing passed"),
                            Err(error) => {
                                warn!(?error, "ACP renderer recreation pairing failed")
                            }
                        }
                    }
                });
            }
        });
    #[cfg(windows)]
    let main_window = main_window.additional_browser_args(
        "--disable-gpu \
         --num-raster-threads=1 \
         --disable-features=msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,AutofillServerCommunication,BackForwardCache,PaintHolding \
         --disable-background-networking \
         --disable-component-update \
         --disable-domain-reliability \
         --disable-sync \
         --metrics-recording-only \
         --no-pings \
         --renderer-process-limit=1 \
         --js-flags=\"--optimize-for-size --max-old-space-size=192\"",
    );
    #[cfg(windows)]
    let main_window = if main_window_config.decorations {
        main_window
    } else {
        main_window.initialization_script(window::frame::initialization_script())
    };
    let main_window = match profile.webview_dir() {
        Some(directory) => {
            main_window.data_directory(browser::profile::win32_webview_path(directory))
        }
        None => main_window,
    };
    let built_window = main_window.build()?;
    window::placement::configure_main_window(&built_window, app.handle());
    #[cfg(windows)]
    {
        let _ = built_window.with_webview(|platform| {
            use webview2_com_sys::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2Settings3, ICoreWebView2Settings4, ICoreWebView2Settings5,
            };
            use windows_core::Interface;
            // SAFETY: platform.controller() is valid inside Tauri's with_webview callback on the WebView2 UI thread.
            unsafe {
                if let Ok(core) = platform.controller().CoreWebView2()
                    && let Ok(settings) = core.Settings()
                {
                    if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
                        let _ = settings3.SetAreBrowserAcceleratorKeysEnabled(false);
                    }
                    if let Ok(settings4) = settings.cast::<ICoreWebView2Settings4>() {
                        let _ = settings4.SetIsPasswordAutosaveEnabled(false);
                        let _ = settings4.SetIsGeneralAutofillEnabled(false);
                    }
                    if let Ok(settings5) = settings.cast::<ICoreWebView2Settings5>() {
                        let _ = settings5.SetIsPinchZoomEnabled(false);
                    }
                }
            }
        });
    }
    Ok(())
}
