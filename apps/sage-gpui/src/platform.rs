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

pub const MOD_KEY: &str = label("Cmd", "Ctrl");

pub const fn choose(
    platform: TargetPlatform,
    mac: &'static str,
    other: &'static str,
) -> &'static str {
    if platform.is_macos() { mac } else { other }
}

pub const fn label(mac: &'static str, other: &'static str) -> &'static str {
    choose(TargetPlatform::CURRENT, mac, other)
}

/// Formats a shortcut label for `platform` (`Ctrl+` -> `Cmd+`, `Alt+Left/Right` -> `Cmd+[/]`).
pub fn format_shortcut_for(platform: TargetPlatform, windows_label: &str) -> String {
    if !platform.is_macos() {
        return windows_label.to_owned();
    }
    [
        ("Ctrl+Shift+C", "Cmd+C"),
        ("Ctrl+Shift+V", "Cmd+V"),
        ("Ctrl+W / Ctrl+F4", "Cmd+W"),
        ("Ctrl+L / Alt+D / F6", "Cmd+L / F6"),
        ("Alt+Left", "Cmd+["),
        ("Alt+Right", "Cmd+]"),
        ("Ctrl+", "Cmd+"),
    ]
    .into_iter()
    .fold(windows_label.to_owned(), |acc, (a, b)| acc.replace(a, b))
}

pub fn back_to_chat_tooltip(chat_title: &str, platform: TargetPlatform) -> String {
    let chord = choose(platform, "Cmd+[", "Alt+Left");
    format!("Back to {chat_title} ({chord})")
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
        traffic_light_position: if mac { Some((12.0, 14.0)) } else { None },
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
        let windows_roots = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(env)
            .collect();
        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Self {
            override_path: env("SAGE_CHROMIUM_PATH"),
            home: env("HOME"),
            windows_roots,
            path_dirs,
        }
    }
}

pub fn chromium_binary_candidates(
    platform: TargetPlatform,
    env: &ChromiumDiscoveryEnv,
) -> Vec<PathBuf> {
    let non_empty = |p: &&PathBuf| !p.as_os_str().is_empty();
    let mut out: Vec<PathBuf> = env
        .override_path
        .iter()
        .filter(non_empty)
        .cloned()
        .collect();
    match platform {
        TargetPlatform::MacOs => {
            let user = env
                .home
                .as_ref()
                .filter(non_empty)
                .map(|h| h.join("Applications"));
            for b in [
                "Google Chrome.app/Contents/MacOS/Google Chrome",
                "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "Brave Browser.app/Contents/MacOS/Brave Browser",
                "Chromium.app/Contents/MacOS/Chromium",
                "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
            ] {
                out.push(PathBuf::from("/Applications").join(b));
                out.extend(user.iter().map(|d| d.join(b)));
            }
        }
        TargetPlatform::Windows => {
            for rel in [
                r"Google\Chrome\Application\chrome.exe",
                r"Chromium\Application\chrome.exe",
                r"Microsoft\Edge\Application\msedge.exe",
            ] {
                out.extend(
                    env.windows_roots
                        .iter()
                        .filter(non_empty)
                        .map(|r| r.join(rel)),
                );
            }
        }
        TargetPlatform::Linux => {
            let bins = [
                "chromium",
                "chromium-browser",
                "google-chrome",
                "google-chrome-stable",
                "microsoft-edge",
                "microsoft-edge-stable",
            ];
            for dir in env
                .path_dirs
                .iter()
                .filter(|d| d.is_absolute() || d.to_string_lossy().starts_with('/'))
            {
                out.extend(bins.iter().map(|n| dir.join(n)));
            }
        }
    }
    out
}
