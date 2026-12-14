//! Real `alacritty_terminal::event::EventListener` (`T1`): answers PTY queries (`CSI 6n`, DA,
//! OSC color & text-area size requests), tracks live shell titles and bells, and guards OSC 52
//! clipboard writes without exposing clipboard reads to untrusted terminal output.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::vte::ansi::Rgb;

const MAX_PENDING_TERMINAL_EVENTS: usize = 64;
const MAX_TITLE_CHARS: usize = 120;
const MAX_OSC52_CLIPBOARD_BYTES: usize = 64 * 1024;
pub const OSC52_COOLDOWN: Duration = Duration::from_secs(3);

/// Returns `true` only when an OSC 52 clipboard write comes from the currently visible, focused,
/// active terminal tab and respects the 3-second rate limit (`A1` / N2).
pub fn admit_osc52_clipboard_write(
    is_visible: bool,
    is_focused: bool,
    is_active_tab: bool,
    last_write: Option<Instant>,
    now: Instant,
) -> bool {
    if !is_visible || !is_focused || !is_active_tab {
        return false;
    }
    last_write.is_none_or(|prev| now.saturating_duration_since(prev) >= OSC52_COOLDOWN)
}

/// Maps a raw shell path or executable stem to a clean user-facing tab title (`A13`).
pub fn friendly_shell_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let stem = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .strip_suffix(".exe")
        .or_else(|| {
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(trimmed)
                .strip_suffix(".EXE")
        })
        .unwrap_or_else(|| trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed));
    match stem.to_ascii_lowercase().as_str() {
        "powershell" => "PowerShell".to_owned(),
        "pwsh" => "PowerShell 7".to_owned(),
        "cmd" => "Command Prompt".to_owned(),
        "" => "Terminal".to_owned(),
        other => other.to_owned(),
    }
}

/// Normalizes an OSC 0/2 title, dropping Windows/Unix executable paths like
/// `C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe` so tabs show the friendly shell
/// name or cwd folder unless the running program sets a meaningful title (`A13`).
pub fn normalize_shell_title(raw: &str) -> Option<String> {
    let cleaned = sanitize_terminal_title(raw);
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let stripped_admin = lower
        .strip_prefix("administrator:")
        .map(str::trim)
        .unwrap_or(lower.as_str());
    let looks_like_exe_path = (stripped_admin.contains('\\') || stripped_admin.contains('/'))
        && (stripped_admin.ends_with(".exe")
            || stripped_admin.contains("\\system32\\")
            || stripped_admin.contains("\\windowspowershell\\"));
    if looks_like_exe_path
        || matches!(
            stripped_admin,
            "windows powershell"
                | "powershell"
                | "powershell.exe"
                | "cmd"
                | "cmd.exe"
                | "command prompt"
        )
    {
        return None;
    }
    Some(cleaned)
}

/// Extracts the most recent OSC 7 working directory (`ESC ] 7 ; file://host/path BEL|ST`) from a
/// PTY byte stream, rejecting UNC paths (`A6`).
pub fn scan_osc7_cwd(bytes: &[u8]) -> Option<PathBuf> {
    let prefix = b"\x1b]7;";
    let mut latest: Option<PathBuf> = None;
    let mut i = 0;
    while i + prefix.len() < bytes.len() {
        if &bytes[i..i + prefix.len()] != prefix {
            i += 1;
            continue;
        }
        let start = i + prefix.len();
        let mut end = start;
        while end < bytes.len() {
            if bytes[end] == 0x07 {
                break;
            }
            if bytes[end] == 0x1b && end + 1 < bytes.len() && bytes[end + 1] == b'\\' {
                break;
            }
            end += 1;
        }
        if end < bytes.len()
            && end > start
            && let Ok(raw_uri) = std::str::from_utf8(&bytes[start..end])
            && let Ok(parsed) = url::Url::parse(raw_uri.trim())
            && parsed.scheme() == "file"
            && let Ok(path) = parsed.to_file_path()
        {
            let text = path.to_string_lossy();
            if !text.starts_with(r"\\") {
                latest = Some(path);
            }
        }
        i = end + 1;
    }
    latest
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalUiEvent {
    PtyWrite(String),
    Title(String),
    ResetTitle,
    Bell,
    ClipboardStore(String),
}

struct ListenerState {
    events: Mutex<VecDeque<TerminalUiEvent>>,
    is_dark: AtomicBool,
    cols: AtomicU16,
    rows: AtomicU16,
    cell_width: AtomicU16,
    cell_height: AtomicU16,
}

#[derive(Clone)]
pub struct TerminalEventListener {
    inner: Arc<ListenerState>,
}

impl TerminalEventListener {
    pub fn new(is_dark: bool, cols: u16, rows: u16, cell_width: u16, cell_height: u16) -> Self {
        Self {
            inner: Arc::new(ListenerState {
                events: Mutex::new(VecDeque::new()),
                is_dark: AtomicBool::new(is_dark),
                cols: AtomicU16::new(cols),
                rows: AtomicU16::new(rows),
                cell_width: AtomicU16::new(cell_width),
                cell_height: AtomicU16::new(cell_height),
            }),
        }
    }

    pub fn update_theme_and_metrics(
        &self,
        is_dark: bool,
        cols: u16,
        rows: u16,
        cell_width: u16,
        cell_height: u16,
    ) {
        self.inner.is_dark.store(is_dark, Ordering::Relaxed);
        self.inner.cols.store(cols, Ordering::Relaxed);
        self.inner.rows.store(rows, Ordering::Relaxed);
        self.inner.cell_width.store(cell_width, Ordering::Relaxed);
        self.inner.cell_height.store(cell_height, Ordering::Relaxed);
    }

    pub fn drain_events(&self) -> Vec<TerminalUiEvent> {
        let mut guard = self
            .inner
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.drain(..).collect()
    }

    fn push_event(&self, event: TerminalUiEvent) {
        let mut guard = self
            .inner
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.len() >= MAX_PENDING_TERMINAL_EVENTS {
            guard.pop_front();
        }
        guard.push_back(event);
    }
}

impl EventListener for TerminalEventListener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) if !text.is_empty() => {
                self.push_event(TerminalUiEvent::PtyWrite(text));
            }
            Event::Title(raw) => match normalize_shell_title(&raw) {
                Some(sanitized) => self.push_event(TerminalUiEvent::Title(sanitized)),
                None => self.push_event(TerminalUiEvent::ResetTitle),
            },
            Event::ResetTitle => {
                self.push_event(TerminalUiEvent::ResetTitle);
            }
            Event::Bell => {
                self.push_event(TerminalUiEvent::Bell);
            }
            Event::ColorRequest(index, formatter) => {
                let is_dark = self.inner.is_dark.load(Ordering::Relaxed);
                let rgb = resolve_query_rgb(index, is_dark);
                let reply = formatter(rgb);
                if !reply.is_empty() {
                    self.push_event(TerminalUiEvent::PtyWrite(reply));
                }
            }
            Event::TextAreaSizeRequest(formatter) => {
                let ws = WindowSize {
                    num_lines: self.inner.rows.load(Ordering::Relaxed).max(1),
                    num_cols: self.inner.cols.load(Ordering::Relaxed).max(1),
                    cell_width: self.inner.cell_width.load(Ordering::Relaxed).max(1),
                    cell_height: self.inner.cell_height.load(Ordering::Relaxed).max(1),
                };
                let reply = formatter(ws);
                if !reply.is_empty() {
                    self.push_event(TerminalUiEvent::PtyWrite(reply));
                }
            }
            Event::ClipboardStore(_, text) => {
                let cleaned: String = text.chars().filter(|&ch| ch != '\0').collect();
                if !cleaned.is_empty() && cleaned.len() <= MAX_OSC52_CLIPBOARD_BYTES {
                    self.push_event(TerminalUiEvent::ClipboardStore(cleaned));
                }
            }
            // Refuse OSC 52 ClipboardLoad so untrusted terminal output cannot exfiltrate clipboard
            // contents (including copied secrets/passwords).
            Event::ClipboardLoad(_, _) => {}
            _ => {}
        }
    }
}

fn sanitize_terminal_title(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    cleaned.trim().to_owned()
}

fn resolve_query_rgb(index: usize, is_dark: bool) -> Rgb {
    // NamedColor::Foreground = 256, Background = 257, Cursor = 258 in alacritty_terminal.
    let hex = match (index, is_dark) {
        (256, true) => 0xeeede6,
        (256, false) => 0x111114,
        (257, true) => 0x151517,
        (257, false) => 0xffffff,
        (258, true) => 0x60a5fa,
        (258, false) => 0x2563eb,
        (0..=15, true) => super::ansi::DARK_ANSI[index],
        (0..=15, false) => super::ansi::LIGHT_ANSI[index],
        (16..=231, _) => {
            let n = (index - 16) as u8;
            let lvl = |v: u8| {
                if v == 0 {
                    0_u32
                } else {
                    55 + u32::from(v) * 40
                }
            };
            (lvl(n / 36) << 16) | (lvl((n % 36) / 6) << 8) | lvl(n % 6)
        }
        (232..=255, _) => {
            let g = 8 + ((index - 232) as u32) * 10;
            (g << 16) | (g << 8) | g
        }
        _ => {
            if is_dark {
                0xeeede6
            } else {
                0x111114
            }
        }
    };
    Rgb {
        r: ((hex >> 16) & 0xff) as u8,
        g: ((hex >> 8) & 0xff) as u8,
        b: (hex & 0xff) as u8,
    }
}
