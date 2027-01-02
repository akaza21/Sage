#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;

use gpui::{App, WindowDecorations, WindowOptions, prelude::*};
use gpui_component::{Root, TitleBar};
use sage_core::error::AppResult;
use sage_core::perf_trace::{self, ActionKind, ActionOutcome, HostLocality, TraceStage};
use sage_core::profile_dir::profile_dir_from_env;
use sage_gpui_core::logging;
use sage_gpui_core::platform::{TargetPlatform, titlebar_chrome};
use sage_gpui_core::runtime::{
    BackendEvent, BackendRuntime, RuntimeEvent, coalesce_runtime_events,
    default_os_sage_profile_dir,
};
use sage_gpui_core::shell_shared::close_guard::{
    enable_shutdown_stall_guard, ensure_window_visible_on_launch_with_state,
    finish_pending_update_swap, handle_explicit_quit, handle_replace_request,
    handle_window_should_close, restore_window_from_tray, take_pending_update_apply,
};
use sage_gpui_core::shell_shared::single_instance::{
    SingleInstanceStatus, clear_running_instance_for_profile, try_acquire_or_activate,
};
use sage_gpui_core::shell_shared::tray::{
    SystemTray, TrayCommand, TrayController, extract_window_hwnd,
};
use sage_gpui_core::shell_shared::window_placement::load_startup_window_options;
use sage_gpui_core::state::{ActiveOverlay, WorkbenchState};
use sage_gpui_core::theme::{
    apply_sage_theme_preset, color_removed_diff_lines, register_bundled_fonts,
};
use sage_gpui_core::theme_icons::SageAssets;
use sage_gpui_core::updater;
use sage_gpui_shell::shell::{WorkbenchView, load_shortcuts, register_keybindings};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

fn init_perf_trace_from_args_or_env() {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--perf-trace"
            && let Some(path) = args.next()
        {
            perf_trace::init_with_output_path(PathBuf::from(path));
            return;
        }
        if let Some(s) = arg.to_str()
            && let Some(path) = s.strip_prefix("--perf-trace=")
            && !path.is_empty()
        {
            perf_trace::init_with_output_path(PathBuf::from(path));
            return;
        }
    }
    let _ = perf_trace::init_from_env();
}

fn resolve_profile_dir() -> AppResult<PathBuf> {
    Ok(profile_dir_from_env()?
        .or_else(default_os_sage_profile_dir)
        .or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(|xdg| PathBuf::from(xdg).join("sage").join("profile"))
        })
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                PathBuf::from(h)
                    .join(".local")
                    .join("share")
                    .join("sage")
                    .join("profile")
            })
        })
        .unwrap_or_else(|| std::env::temp_dir().join("sage-profile")))
}

fn main() {
    sage_remote_transport::askpass::run_askpass_helper_if_requested();
    sage_browser::run_stdio_helper_if_requested();
    sage_acp_service::run_agents_mcp_bridge_if_requested();
    sage_acp_service::run_artifacts_mcp_bridge_if_requested();
    sage_voice::run_stdio_worker_if_requested();

    init_perf_trace_from_args_or_env();
    let startup_action = perf_trace::begin_action(ActionKind::StartupBoot, HostLocality::Local);

    sage_acp_core::look_for_installed_harnesses();
    // SAFETY: this runs before Sage starts any thread.
    unsafe { sage_acp_core::complete_search_path() };

    let profile_dir = match resolve_profile_dir() {
        Ok(dir) => dir,
        Err(err) => {
            logging::show_startup_error(&format!(
                "Sage did not start.\n\n{}",
                err.public_message()
            ));
            std::process::exit(1);
        }
    };
    #[cfg(target_os = "linux")]
    let display = match sage_gpui::linux_display::reachable(gpui::GraphicalEnvironment::detect()) {
        Ok(display) => display,
        Err(problem) => {
            logging::show_startup_error(&format!("Sage did not start.\n\n{problem}\n"));
            std::process::exit(1);
        }
    };
    let _instance_guard = match try_acquire_or_activate(&profile_dir) {
        SingleInstanceStatus::Acquired(guard) => guard,
        SingleInstanceStatus::ActivatedExisting => return,
        SingleInstanceStatus::StillClosing => {
            logging::show_startup_error(
                "Sage was closed but has not ended yet, so it cannot start again.\n\nWait a moment and open Sage again. If this message comes back, end Sage in Task Manager first.",
            );
            return;
        }
    };
    let owns_profile_lock = _instance_guard.owns_lock();
    enable_shutdown_stall_guard();

    let logs_dir = profile_dir.join("logs");
    logging::install_logging_and_panic_hook(&logs_dir);

    let open_span = perf_trace::enter_stage(startup_action, TraceStage::HostWorker);
    let runtime = match BackendRuntime::open_in(profile_dir) {
        Ok(runtime) => runtime,
        Err(err) => {
            let problem = "Sage could not open its backend profile.";
            logging::report_startup_failure(&logs_dir, problem, &err.to_string());
            std::process::exit(1);
        }
    };
    open_span.finish(0, 0);
    if let Some(open_path) = std::env::var_os("SAGE_OPEN_PROJECT") {
        let _ = runtime.create_project(std::path::Path::new(&open_path));
    }

    let application = gpui_platform::application().with_assets(SageAssets);
    #[cfg(target_os = "linux")]
    let application = application.with_windowing(gpui::WindowingRequest::Windowed(display));
    application
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            if !register_bundled_fonts(cx) {
                tracing::warn!("failed to register bundled Google Sans Flex UI font");
            }
            color_removed_diff_lines();
            load_shortcuts(runtime.settings(), cx);
            register_keybindings(cx);

            let state_span = perf_trace::enter_stage(startup_action, TraceStage::UiApply);
            let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
            state.update(cx, |s, _| {
                s.show_startup_editor();
                if !s.onboarding_completed
                    && s.projects.is_empty()
                    && s.unscoped_chats.is_empty()
                    && std::env::var_os("SAGE_SKIP_ONBOARDING").is_none()
                {
                    s.overlay = Some(ActiveOverlay::Onboarding);
                }
            });
            let (initial_theme, initial_preset) = {
                let s = state.read(cx);
                s.sync_active_line_highlight();
                (s.theme, s.dark_preset)
            };
            apply_sage_theme_preset(initial_theme, initial_preset, None, cx);
            state_span.finish(0, 0);

            // Bridge live Tokio broadcast events into GPUI's foreground executor
            // BEFORE post-first-frame background discovery starts.
            let mut rx = runtime.subscribe_runtime_events();
            if updater::staging::read_install_receipt(runtime.profile_dir()).is_some() {
                let rec_profile = runtime.profile_dir().to_path_buf();
                let rec_state = state.downgrade();
                cx.spawn(async move |cx| {
                    let notice = sage_core::rt::spawn_blocking(move || {
                        let current = updater::CurrentBuild::detect();
                        updater::staging::reconcile_startup_install_receipt(
                            &rec_profile,
                            &current,
                        )
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(notice) = notice {
                        cx.update(|cx| {
                            if let Some(ent) = rec_state.upgrade() {
                                ent.update(cx, |s, cx| match notice {
                                    updater::UpdateStartupNotice::Succeeded { version } => {
                                        s.push_toast(format!("Updated Sage to {version}."), false);
                                        cx.notify();
                                    }
                                    updater::UpdateStartupNotice::Failed {
                                        target_version,
                                        detail,
                                    } => {
                                        s.push_toast(
                                            format!(
                                                "Update to {target_version} did not complete: {detail}"
                                            ),
                                            true,
                                        );
                                        cx.notify();
                                    }
                                });
                            }
                        });
                    }
                })
                .detach();
            } else {
                let prune_profile = runtime.profile_dir().to_path_buf();
                sage_core::rt::spawn_blocking(move || {
                    updater::staging::prune_stale_staged_dirs(&prune_profile);
                });
            }
            let runtime_idle = runtime.clone();
            runtime.tokio_handle().spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                tick.tick().await;
                loop {
                    tick.tick().await;
                    let pressure = runtime_idle.is_under_memory_pressure();
                    let _ = runtime_idle
                        .lsp()
                        .reap_idle_servers_with_pressure(pressure)
                        .await;
                }
            });
            let weak_state = state.downgrade();
            cx.spawn(async move |cx| {
                loop {
                    let first = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(RecvError::Lagged(_)) => RuntimeEvent::Local(BackendEvent::Resync),
                        Err(RecvError::Closed) => break,
                    };
                    let mut batch = vec![first];
                    while batch.len() < 128 {
                        match rx.try_recv() {
                            Ok(ev) => batch.push(ev),
                            Err(TryRecvError::Lagged(_)) => {
                                batch.push(RuntimeEvent::Local(BackendEvent::Resync));
                            }
                            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                        }
                    }
                    let coalesced = coalesce_runtime_events(batch);
                    let keep_going = cx.update(|cx| {
                        if let Some(entity) = weak_state.upgrade() {
                            entity
                                .update(cx, |state, cx| state.handle_runtime_events(coalesced, cx));
                            true
                        } else {
                            false
                        }
                    });
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();

            let (window_bounds, display_id, want_maximized) =
                load_startup_window_options(&runtime, cx);
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some("Sage".into());
            let chrome = titlebar_chrome(TargetPlatform::CURRENT);
            if let Some((x, y)) = chrome.traffic_light_position {
                titlebar.traffic_light_position = Some(gpui::point(gpui::px(x), gpui::px(y)));
            }
            let mut options = WindowOptions {
                window_bounds: Some(window_bounds),
                display_id,
                titlebar: Some(titlebar),
                focus: true,
                show: true,
                ..TitleBar::window_options()
            };
            if cfg!(target_os = "linux") {
                options.window_decorations = Some(WindowDecorations::Client);
            }
            let opened = cx.open_window(options, |window, cx| {
                apply_sage_theme_preset(initial_theme, initial_preset, Some(window), cx);
                sage_acp_core::visibility::set_window_minimized(false);
                let close_state = state.clone();
                window.on_window_should_close(cx, move |window, cx| {
                    handle_window_should_close(&close_state, window, cx)
                });
                let view = cx.new(|cx| {
                    WorkbenchView::new_with_titlebar(
                        state.clone(),
                        Rc::new(sage_gpui_titlebar::render_titlebar),
                        window,
                        cx,
                    )
                });
                cx.new(|cx| Root::new(view, window, cx))
            });
            let window_handle = match opened {
                Ok(handle) => handle,
                Err(err) => {
                    let problem = "Sage could not open its window. Check that a graphics driver for this device is installed and up to date.";
                    logging::report_startup_failure(&logs_dir, problem, &format!("{err:#}"));
                    std::process::exit(1);
                }
            };

            // Defer optional launch probes, maintenance, and remote auto-connect until after
            // the first painted GPUI frame (#1435, #1383).
            static POST_FIRST_FRAME: Once = Once::new();
            let post_frame_rt = runtime.clone();
            let post_frame_state = state.clone();
            let (tray_tx, mut tray_rx) = tokio::sync::mpsc::channel(16);
            let main_hwnd = window_handle
                .update(cx, |_, window, _| {
                    ensure_window_visible_on_launch_with_state(window, want_maximized);
                    window.on_next_frame(move |window, cx| {
                        ensure_window_visible_on_launch_with_state(window, want_maximized);
                        let _ = perf_trace::mark_first_frame(startup_action);
                        let _ = perf_trace::complete_action(
                            startup_action,
                            ActionOutcome::Completed,
                        );
                        POST_FIRST_FRAME.call_once(|| {
                            post_frame_state.update(cx, |s, cx| {
                                s.finish_deferred_startup(cx);
                                s.start_auto_connect_saved_hosts(cx);
                            });
                            post_frame_rt.spawn_deferred_startup_maintenance();
                            post_frame_rt.spawn_harness_discovery();
                            let last_run = post_frame_rt.clone();
                            sage_core::rt::spawn_blocking(move || {
                                sage_acp_core::load_folders_beside_home();
                                last_run.finish_interrupted_saves();
                            });
                        });
                    });
                    extract_window_hwnd(window)
                })
                .unwrap_or(0);
            let initial_active = state.read(cx).active_turn_count();
            let tray = SystemTray::start(
                runtime.profile_dir(),
                main_hwnd,
                initial_active,
                owns_profile_lock,
                tray_tx,
            );
            cx.set_global(TrayController(tray.clone()));
            let tray_quit = tray.clone();
            let quit_profile_dir = runtime.profile_dir().to_path_buf();
            cx.on_app_quit(move |_| {
                tray_quit.shutdown();
                clear_running_instance_for_profile(&quit_profile_dir);
                async {}
            })
            .detach();
            // Register runtime teardown AFTER window/shell quit hooks and await all
            // tracked QuitFlushGuard holders before closing remote hosts & SQLite (#1443).
            let runtime_quit = runtime.clone();
            cx.on_app_quit(move |cx| {
                let rt = runtime_quit.clone();
                let pending_update = take_pending_update_apply(cx);
                let profile = rt.profile_dir().to_path_buf();
                async move {
                    let _ = rt.await_quit_flushes().await;
                    rt.flush_durable_writers();
                    rt.repo_state().shutdown_watches();
                    rt.lsp().shutdown_all_blocking();
                    rt.shutdown_background_workers();
                    if let Some(staged) = pending_update {
                        finish_pending_update_swap(&profile, staged);
                    }
                }
            })
            .detach();
            let tray_state = state.clone();
            cx.spawn(async move |cx| {
                while let Some(cmd) = tray_rx.recv().await {
                    let _ = window_handle.update(cx, |_, window, cx| match cmd {
                        TrayCommand::RestoreWindow => restore_window_from_tray(window),
                        TrayCommand::OpenNotifiedChat => {
                            restore_window_from_tray(window);
                            tray_state.update(cx, |state, cx| state.open_notified_chat(cx));
                        }
                        TrayCommand::RequestQuit => {
                            handle_explicit_quit(&tray_state, window, cx)
                        }
                        TrayCommand::RequestReplace => {
                            handle_replace_request(&tray_state, window, cx)
                        }
                    });
                }
            })
            .detach();
        });
}
