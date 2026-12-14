//! Real `alacritty_terminal::event::EventListener` (`T1`): answers PTY queries (`CSI 6n`, DA,
//! OSC color & text-area size requests), tracks live shell titles and bells, and guards OSC 52
//! clipboard writes without exposing clipboard reads to untrusted terminal output.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::vte::ansi::Rgb;

const MAX_PENDING_TERMINAL_EVENTS: usize = 64;
const MAX_TITLE_CHARS: usize = 120;
const MAX_OSC52_CLIPBOARD_BYTES: usize = 64 * 1024;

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
            Event::Title(raw) => {
                let sanitized = sanitize_terminal_title(&raw);
                if !sanitized.is_empty() {
                    self.push_event(TerminalUiEvent::Title(sanitized));
                }
            }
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
