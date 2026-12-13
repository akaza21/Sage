#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Bounds, SharedString, WindowBounds, WindowDecorations, WindowOptions,
    prelude::*, px, size,
};
use gpui_component::{Root, TitleBar};
use sage_gpui::runtime::{
    BackendEvent, BackendRuntime, coalesce_backend_events, resolve_profile_dir,
};
use sage_gpui::shell::close_guard::{
    handle_explicit_quit, handle_window_should_close, restore_window_from_tray,
};
use sage_gpui::shell::single_instance::{SingleInstanceStatus, try_acquire_or_activate};
use sage_gpui::shell::tray::{SystemTray, TrayCommand, TrayController, extract_window_hwnd};
use sage_gpui::shell::{WorkbenchView, register_keybindings};
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::{
    apply_sage_theme_preset, list_embedded_harness_svgs, load_embedded_harness_svg,
    register_bundled_fonts,
};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

gpui_kit_assets::icon_assets!(
    SageExtraIcons,
    [
        Archive,
        Bot,
        Brain,
        CircleAlert,
        Columns2,
        CornerDownLeft,
        Cpu,
        Eye,
        FileDiff,
        FileText,
        Folder,
        FolderOpen,
        FolderPlus,
        GitBranch,
        GitPullRequest,
        Globe,
        Hand,
        House,
        Images,
        Laptop,
        Layers,
        LayoutGrid,
        Lightbulb,
        ListChecks,
        ListTree,
        Lock,
        MessageSquare,
        Mic,
        Pencil,
        Pin,
        PinOff,
        Plug,
        RefreshCw,
        RotateCw,
        Search,
        Settings,
        Shield,
        ShieldAlert,
        ShieldCheck,
        Slash,
        Sparkles,
        SquarePen,
        Terminal,
        Wrench
    ]
);

struct SageAssets;

impl AssetSource for SageAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = load_embedded_harness_svg(path) {
            return Ok(Some(bytes));
        }
        if let Some(bytes) = SageExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths = gpui_kit_assets::Assets.list(path)?;
        paths.extend(SageExtraIcons.list(path)?);
        paths.extend(list_embedded_harness_svgs(path));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    #[cfg(windows)]
    sage_browser::run_stdio_helper_if_requested();
    sage_acp_service::run_agents_mcp_bridge_if_requested();
    sage_acp_service::run_artifacts_mcp_bridge_if_requested();
    sage_workspace::search::helper_protocol::run_stdio_helper_if_requested();
    sage_voice::run_stdio_worker_if_requested();

    let profile_dir = resolve_profile_dir();
    let _instance_guard = match try_acquire_or_activate(&profile_dir) {
        SingleInstanceStatus::Acquired(guard) => guard,
        SingleInstanceStatus::ActivatedExisting => return,
    };

    let logs_dir = profile_dir.join("logs");
    install_logging_and_panic_hook(&logs_dir);

    let runtime = match BackendRuntime::open_default() {
        Ok(runtime) => runtime,
        Err(err) => {
            report_startup_failure(&logs_dir, &err.to_string());
            std::process::exit(1);
        }
    };
    if let Some(open_path) = std::env::var_os("SAGE_OPEN_PROJECT") {
        let _ = runtime.create_project(std::path::Path::new(&open_path));
    }

    gpui_platform::application()
        .with_assets(SageAssets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            if !register_bundled_fonts(cx) {
                tracing::warn!("failed to register bundled Google Sans Flex UI font");
            }
            register_keybindings(cx);

            let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
            state.update(cx, |s, _| {
                if !s.onboarding_completed
                    && s.projects.is_empty()
                    && s.unscoped_chats.is_empty()
                    && std::env::var_os("SAGE_SKIP_ONBOARDING").is_none()
                {
                    s.overlay = Some(sage_gpui::state::ActiveOverlay::Onboarding);
                }
            });
            let (initial_theme, initial_preset) = {
                let s = state.read(cx);
                (s.theme, s.dark_preset)
            };
            apply_sage_theme_preset(initial_theme, initial_preset, None, cx);

            // Bridge live Tokio broadcast events into GPUI's foreground executor
            // BEFORE spawning background discovery so early HarnessesUpdated events
            // are never missed.
            let mut rx = runtime.subscribe();
            let runtime_quit = runtime.clone();
            cx.on_app_quit(move |_| {
                let rt = runtime_quit.clone();
                async move {
                    rt.shutdown_background_workers();
                }
            })
            .detach();
            let runtime_idle = runtime.clone();
            runtime.tokio_handle().spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                tick.tick().await;
                loop {
                    tick.tick().await;
                    runtime_idle
                        .acp()
                        .release_idle_runtimes(std::time::Instant::now());
                }
            });
            runtime.spawn_harness_discovery();
            let weak_state = state.downgrade();
            cx.spawn(async move |cx| {
                loop {
                    let first = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(RecvError::Lagged(_)) => BackendEvent::Resync,
                        Err(RecvError::Closed) => break,
                    };
                    let mut batch = vec![first];
                    while batch.len() < 128 {
                        match rx.try_recv() {
                            Ok(ev) => batch.push(ev),
                            Err(TryRecvError::Lagged(_)) => batch.push(BackendEvent::Resync),
                            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                        }
                    }
                    let coalesced = coalesce_backend_events(batch);
                    let keep_going = cx.update(|cx| {
                        if let Some(entity) = weak_state.upgrade() {
                            entity
                                .update(cx, |state, cx| state.handle_backend_events(coalesced, cx));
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

            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some("Sage".into());
            let mut options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(titlebar),
                ..TitleBar::window_options()
            };
            if cfg!(target_os = "linux") {
                options.window_decorations = Some(WindowDecorations::Client);
            }
            let window_handle = cx
                .open_window(options, |window, cx| {
                    apply_sage_theme_preset(initial_theme, initial_preset, Some(window), cx);
                    sage_acp_core::visibility::set_window_minimized(!window.is_window_active());
                    let close_state = state.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        handle_window_should_close(&close_state, window, cx)
                    });
                    let view = cx.new(|cx| WorkbenchView::new(state.clone(), window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                })
                .expect("open Sage GPUI window");

            let (tray_tx, mut tray_rx) = tokio::sync::mpsc::channel(16);
            let main_hwnd = window_handle
                .update(cx, |_, window, _| extract_window_hwnd(window))
                .unwrap_or(0);
            let initial_active = state.read(cx).active_turn_count();
            let tray = SystemTray::start(runtime.profile_dir(), main_hwnd, initial_active, tray_tx);
            cx.set_global(TrayController(tray.clone()));
            let tray_quit = tray.clone();
            cx.on_app_quit(move |_| {
                tray_quit.shutdown();
                async {}
            })
            .detach();
            let tray_state = state.clone();
            cx.spawn(async move |cx| {
                while let Some(cmd) = tray_rx.recv().await {
                    let _ = window_handle.update(cx, |_, window, cx| match cmd {
                        TrayCommand::RestoreWindow => restore_window_from_tray(window),
                        TrayCommand::RequestQuit => handle_explicit_quit(&tray_state, window, cx),
                    });
                }
            })
            .detach();
        });
}

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
const LOG_KEEP_FILES: usize = 3;
const PANIC_LOG_MAX_BYTES: u64 = 512 * 1024;

struct RollingLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RollingLog {
    fn open(path: PathBuf) -> Self {
        let _ = path.parent().map(fs::create_dir_all);
        let written = fs::metadata(&path).map_or(0, |m| m.len());
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        Self {
            path,
            file,
            written,
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if self.written.saturating_add(buf.len() as u64) > LOG_MAX_BYTES {
            self.file = None;
            for idx in (1..LOG_KEEP_FILES).rev() {
                let from = if idx == 1 {
                    self.path.clone()
                } else {
                    rotated(&self.path, idx - 1)
                };
                let _ = fs::rename(&from, rotated(&self.path, idx));
            }
            self.written = 0;
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)
                .ok();
        }
        if let Some(f) = self.file.as_mut()
            && f.write_all(buf).is_ok()
        {
            self.written = self.written.saturating_add(buf.len() as u64);
        }
    }
}

fn rotated(base: &Path, idx: usize) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!(".{idx}"));
    PathBuf::from(name)
}

#[derive(Clone)]
struct TeeLogMaker(Arc<Mutex<RollingLog>>);
struct TeeLogGuard<'a>(&'a Mutex<RollingLog>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeLogMaker {
    type Writer = TeeLogGuard<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        TeeLogGuard(&self.0)
    }
}

impl Write for TeeLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Ok(mut log) = self.0.lock() {
            log.write_bytes(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        Ok(())
    }
}

fn install_logging_and_panic_hook(logs_dir: &Path) {
    let maker = TeeLogMaker(Arc::new(Mutex::new(RollingLog::open(
        logs_dir.join("sage-gpui.log"),
    ))));
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(maker)
        .try_init();
    let panic_path = logs_dir.join("sage-panic.log");
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        let loc = info.location().map_or_else(
            || "<unknown>".to_owned(),
            |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
        );
        let thr = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let entry = format!(
            "=== PANIC ts_ms={} thread={thr} location={loc} ===\n{payload}\nBacktrace:\n{}\n",
            sage_core::time::now_millis(),
            std::backtrace::Backtrace::force_capture()
        );
        append_panic_log(&panic_path, &entry);
        let _ = io::stderr().write_all(entry.as_bytes());
    }));
}

fn append_panic_log(path: &Path, entry: &str) {
    let _ = path.parent().map(fs::create_dir_all);
    if fs::metadata(path).is_ok_and(|m| m.len() >= PANIC_LOG_MAX_BYTES) {
        let _ = fs::rename(path, rotated(path, 1));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(entry.as_bytes());
    }
}

fn report_startup_failure(logs_dir: &Path, detail: &str) {
    let path = logs_dir.join("sage-panic.log");
    tracing::error!(error = %detail, "Sage failed to start");
    append_panic_log(
        &path,
        &format!(
            "=== STARTUP FAILURE ts_ms={} ===\n{detail}\n",
            sage_core::time::now_millis()
        ),
    );
    let msg = format!(
        "Sage could not open its backend profile.\n\n{detail}\n\nDetails were logged to:\n{}",
        path.display()
    );
    let _ = io::stderr().write_all(msg.as_bytes());
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::PCWSTR;
        let title: Vec<u16> = "Sage Startup Error\0".encode_utf16().collect();
        let body: Vec<u16> = format!("{msg}\0").encode_utf16().collect();
        // SAFETY: `body` and `title` are NUL-terminated UTF-16 buffers kept alive for the call.
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(body.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
