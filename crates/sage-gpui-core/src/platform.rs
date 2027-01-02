//! Cross-platform macOS/Windows/Linux parity definitions for shortcuts, titlebar chrome,
//! and headless Chromium bundle discovery.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    MacOs,
    Windows,
    Linux,
}

impl TargetPlatform {
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Linux
    };
    pub const fn is_macos(self) -> bool {
        matches!(self, Self::MacOs)
    }
    pub const fn has_system_tray(self) -> bool {
        matches!(self, Self::Windows)
    }
}

pub const fn choose(p: TargetPlatform, mac: &'static str, other: &'static str) -> &'static str {
    if p.is_macos() { mac } else { other }
}
pub const fn label(mac: &'static str, other: &'static str) -> &'static str {
    choose(TargetPlatform::CURRENT, mac, other)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitlebarChrome {
    pub height_px: f32,
    pub traffic_light_position: Option<(f32, f32)>,
    pub left_inset_px: f32,
    pub show_custom_window_controls: bool,
}

pub const fn titlebar_chrome(platform: TargetPlatform) -> TitlebarChrome {
    let mac = platform.is_macos();
    TitlebarChrome {
        height_px: 40.0,
        traffic_light_position: if mac { Some((12.0, 12.0)) } else { None },
        left_inset_px: if mac { 74.0 } else { 0.0 },
        show_custom_window_controls: !mac,
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChromiumDiscoveryEnv {
    pub override_path: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub windows_roots: Vec<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
}

impl ChromiumDiscoveryEnv {
    pub fn from_process_env() -> Self {
        let env = |k| std::env::var_os(k).map(PathBuf::from);
        Self {
            override_path: env("SAGE_CHROMIUM_PATH"),
            home: env("HOME"),
            windows_roots: ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(env)
                .collect(),
            path_dirs: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
        }
    }
}

const MAC_BUNDLES: &[&str] = &[
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "Brave Browser.app/Contents/MacOS/Brave Browser",
    "Chromium.app/Contents/MacOS/Chromium",
    "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
];
const WIN_CHROMIUM: &[&str] = &[
    r"Google\Chrome\Application\chrome.exe",
    r"Chromium\Application\chrome.exe",
    r"Microsoft\Edge\Application\msedge.exe",
];
const LINUX_CHROMIUM: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "microsoft-edge",
    "microsoft-edge-stable",
];

pub fn chromium_binary_candidates(
    platform: TargetPlatform,
    env: &ChromiumDiscoveryEnv,
) -> Vec<PathBuf> {
    let ok = |p: &&PathBuf| !p.as_os_str().is_empty();
    let mut out: Vec<PathBuf> = env.override_path.iter().filter(ok).cloned().collect();
    match platform {
        TargetPlatform::MacOs => {
            let user = env.home.as_ref().filter(ok).map(|h| h.join("Applications"));
            for b in MAC_BUNDLES {
                out.push(PathBuf::from("/Applications").join(b));
                out.extend(user.iter().map(|d| d.join(b)));
            }
        }
        TargetPlatform::Windows => {
            for rel in WIN_CHROMIUM {
                out.extend(env.windows_roots.iter().filter(ok).map(|r| r.join(rel)));
            }
        }
        TargetPlatform::Linux => {
            for dir in env
                .path_dirs
                .iter()
                .filter(|d| d.is_absolute() || d.to_string_lossy().starts_with('/'))
            {
                out.extend(LINUX_CHROMIUM.iter().map(|n| dir.join(n)));
            }
        }
    }
    out
}

/// Pure startup window presentation policy: a fresh launch must never remain
/// minimized (`IsIconic`) or hidden, while preserving a visible normal/maximized window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchWindowAction {
    KeepVisible,
    RestoreFromMinimized,
    ShowNormal,
}

pub fn decide_launch_window_action(is_iconic: bool, is_visible: bool) -> LaunchWindowAction {
    if is_iconic {
        LaunchWindowAction::RestoreFromMinimized
    } else if !is_visible {
        LaunchWindowAction::ShowNormal
    } else {
        LaunchWindowAction::KeepVisible
    }
}

/// Local calendar date `(year, month, day)`.
pub type LocalDay = (i32, u32, u32);

/// Converts a Unix timestamp in milliseconds to local `(year, month, day)` and `HH:MM`.
pub fn local_ymd_hm(ts_ms: i64) -> (LocalDay, String) {
    let at = |year: i32, month: i32, day: i32, hour: i32, minute: i32| {
        let time = format!("{:02}:{:02}", hour.max(0), minute.max(0));
        let day = (year + 1900, (month + 1).max(1) as u32, day.max(1) as u32);
        (day, time)
    };
    let secs = ts_ms.div_euclid(1000);
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Ctm {
            sec: i32,
            min: i32,
            hour: i32,
            mday: i32,
            mon: i32,
            year: i32,
            wday: i32,
            yday: i32,
            isdst: i32,
        }
        unsafe extern "C" {
            fn _localtime64_s(tm: *mut Ctm, time: *const i64) -> i32;
        }
        let mut tm = Ctm::default();
        // SAFETY: `tm` is zero-initialized and `secs` is a valid stack i64 pointer for UCRT `_localtime64_s`.
        if unsafe { _localtime64_s(&mut tm, &secs) } == 0 {
            return at(tm.year, tm.mon, tm.mday, tm.hour, tm.min);
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: `libc::tm` is a plain C struct; zero-initialization produces valid storage for `localtime_r`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = secs as libc::time_t;
        // SAFETY: zeroed `libc::tm` and valid `time_t` pointer passed to POSIX `localtime_r`.
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return at(tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min);
        }
    }
    at(70, 0, 1, 0, 0)
}
