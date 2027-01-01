use sage_core::sync::lock;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::vte::ansi::{NamedColor, Rgb};

use super::cells::indexed_color;

const MAX_PENDING_TERMINAL_EVENTS: usize = 64;
const MAX_TITLE_CHARS: usize = 120;
const MAX_OSC52_CLIPBOARD_BYTES: usize = 64 * 1024;
pub const OSC52_COOLDOWN: Duration = Duration::from_secs(3);
pub fn admit_osc52_clipboard_write(
    is_visible: bool,
    is_focused: bool,
    is_active_tab: bool,
    last_write: Option<Instant>,
    now: Instant,
) -> bool {
    let rested = |last| now.saturating_duration_since(last) >= OSC52_COOLDOWN;
    is_visible && is_focused && is_active_tab && last_write.is_none_or(rested)
}

pub(super) fn friendly_shell_name(shell_path: &str) -> String {
    let path = shell_path.trim().to_ascii_lowercase();
    let file = path.rsplit(['/', '\\']).next().unwrap_or(&path);
    match file.strip_suffix(".exe").unwrap_or(file) {
        "powershell" => "PowerShell",
        "pwsh" => "PowerShell 7",
        "cmd" => "Command Prompt",
        "" => "Terminal",
        other => other,
    }
    .to_owned()
}

fn meaningful_title(raw: &str) -> Option<String> {
    let shown = raw.chars().filter(|ch| !ch.is_control());
    let title: String = shown.take(MAX_TITLE_CHARS).collect();
    let title = title.trim();
    let lower = title.to_ascii_lowercase();
    let name = lower
        .strip_prefix("administrator:")
        .map_or(lower.as_str(), str::trim);
    let is_program_path = name.contains(['\\', '/'])
        && (name.ends_with(".exe")
            || name.contains("\\system32\\")
            || name.contains("\\windowspowershell\\"));
    let is_shell = matches!(
        name,
        "windows powershell"
            | "powershell"
            | "powershell.exe"
            | "cmd"
            | "cmd.exe"
            | "command prompt"
    );
    (!title.is_empty() && !is_program_path && !is_shell).then(|| title.to_owned())
}

const ESCAPE: u8 = 0x1b;
const OSC7_PREFIX: &[u8] = b"\x1b]7;";
const MAX_OSC7_TAIL_BYTES: usize = 4096;
#[derive(Default)]
pub struct Osc7Scanner {
    tail: Vec<u8>,
}

impl Osc7Scanner {
    pub fn push(&mut self, chunk: &[u8]) -> Option<PathBuf> {
        let mut unread = std::mem::take(&mut self.tail);
        unread.extend_from_slice(chunk);
        let mut rest = unread.as_slice();
        let mut latest = None;
        while let Some(at) = rest.iter().position(|byte| *byte == ESCAPE) {
            rest = &rest[at..];
            let Some(address) = rest.strip_prefix(OSC7_PREFIX) else {
                if OSC7_PREFIX.starts_with(rest) {
                    self.keep(rest);
                    break;
                }
                rest = &rest[1..];
                continue;
            };
            let Some((address, after)) = split_at_terminator(address) else {
                self.keep(rest);
                break;
            };
            latest = local_folder(address).or(latest);
            rest = after;
        }
        latest
    }

    fn keep(&mut self, unfinished: &[u8]) {
        if unfinished.len() <= MAX_OSC7_TAIL_BYTES {
            self.tail = unfinished.to_vec();
        }
    }
}

fn split_at_terminator(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    (0..bytes.len()).find_map(|at| {
        let (address, rest) = bytes.split_at(at);
        let after = rest
            .strip_prefix(b"\x07")
            .or_else(|| rest.strip_prefix(b"\x1b\\"))?;
        Some((address, after))
    })
}

fn local_folder(address: &[u8]) -> Option<PathBuf> {
    let address = url::Url::parse(std::str::from_utf8(address).ok()?.trim()).ok()?;
    let folder = (address.scheme() == "file").then(|| address.to_file_path().ok())??;
    (!folder.to_string_lossy().starts_with(r"\\")).then_some(folder)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalUiEvent {
    PtyWrite(String),
    Title(Option<String>),
    Bell,
    ClipboardStore(String),
}

struct ListenerState {
    events: Mutex<VecDeque<TerminalUiEvent>>,
    shown: Mutex<(bool, WindowSize)>,
}

#[derive(Clone)]
pub struct TerminalEventListener {
    inner: Arc<ListenerState>,
}

impl TerminalEventListener {
    pub fn new(is_dark: bool, size: WindowSize) -> Self {
        Self {
            inner: Arc::new(ListenerState {
                events: Mutex::default(),
                shown: Mutex::new((is_dark, size)),
            }),
        }
    }

    pub(super) fn update(&self, is_dark: bool, size: WindowSize) {
        *lock(&self.inner.shown) = (is_dark, size);
    }

    pub fn drain_events(&self) -> Vec<TerminalUiEvent> {
        lock(&self.inner.events).drain(..).collect()
    }

    fn push_event(&self, event: TerminalUiEvent) {
        let mut events = lock(&self.inner.events);
        if events.len() >= MAX_PENDING_TERMINAL_EVENTS {
            events.pop_front();
        }
        events.push_back(event);
    }
}

impl EventListener for TerminalEventListener {
    fn send_event(&self, event: Event) {
        let (is_dark, size) = *lock(&self.inner.shown);
        self.push_event(match event {
            Event::PtyWrite(text) => TerminalUiEvent::PtyWrite(text),
            Event::Title(raw) => TerminalUiEvent::Title(meaningful_title(&raw)),
            Event::ResetTitle => TerminalUiEvent::Title(None),
            Event::Bell => TerminalUiEvent::Bell,
            Event::ColorRequest(index, reply) => {
                TerminalUiEvent::PtyWrite(reply(queried_color(index, is_dark)))
            }
            Event::TextAreaSizeRequest(reply) => TerminalUiEvent::PtyWrite(reply(size)),
            Event::ClipboardStore(_, text) => {
                let text = text.replace('\0', "");
                if text.is_empty() || text.len() > MAX_OSC52_CLIPBOARD_BYTES {
                    return;
                }
                TerminalUiEvent::ClipboardStore(text)
            }
            _ => return,
        });
    }
}

fn queried_color(index: usize, is_dark: bool) -> Rgb {
    const BACKGROUND: usize = NamedColor::Background as usize;
    const CURSOR: usize = NamedColor::Cursor as usize;
    let color = match (index, is_dark) {
        (0..=255, _) => indexed_color(index as u8, is_dark),
        (BACKGROUND, true) => 0x151517,
        (BACKGROUND, false) => 0xffffff,
        (CURSOR, true) => 0x60a5fa,
        (CURSOR, false) => 0x2563eb,
        (_, true) => 0xeeede6,
        (_, false) => 0x111114,
    };
    let [_, r, g, b] = color.to_be_bytes();
    Rgb { r, g, b }
}
