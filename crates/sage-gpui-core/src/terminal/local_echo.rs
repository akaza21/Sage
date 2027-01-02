//! Mosh-style speculative local echo overlay for high-latency remote terminals.
//!
//! Safety invariant: `LocalEchoPredictor` never mutates `alacritty_terminal::Term`.
//! Predictions render strictly as a visual overlay onto `TerminalGridSnapshot`, stay
//! `Tentative` (unpainted) on the first keystroke of every line until confirmed by
//! authoritative remote echo, and fail closed on password prompts, TUI modes,
//! divergence, stale timeouts, or remote disconnect.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags as CellFlags;
use gpui::Hsla;
use sage_host_protocol::id::HostId;
use sage_workbench_store::TerminalLocalEchoMode;

use crate::runtime::BackendRuntime;
use crate::theme::SagePalette;

use super::ansi::{CellSpan, GridTextRun, TerminalGridSnapshot};
use super::cells::cell_text;

pub const MAX_PENDING_PREDICTIONS: usize = 64;
pub const AUTO_ENABLE_RTT_MS: u32 = 100;
pub const AUTO_DISABLE_RTT_MS: u32 = 60;
pub const MIN_STALE_PREDICTION_TIMEOUT: Duration = Duration::from_millis(1_000);

const SECRET_PROMPT_TOKENS: &str = "password|passphrase|passcode|pin:|token:|secret:|otp:|verification code|[sudo]|enter key|gpg|ssh-add";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredictedCell {
    pub row: usize,
    pub col: usize,
    pub ch: char,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalEchoContext {
    pub mode: TerminalLocalEchoMode,
    pub rtt_ms: Option<u32>,
    pub connected: bool,
    pub ended: bool,
    pub ime_composing: bool,
}

#[derive(Clone, Copy)]
struct PendingPrediction {
    cell: PredictedCell,
    sent_at: Instant,
}

#[derive(Default)]
pub struct LocalEchoPredictor {
    is_remote: bool,
    echo_reset_flag: Option<Arc<AtomicBool>>,
    auto_enabled: bool,
    active: bool,
    confirmed_anchor: Option<(usize, usize)>,
    pending: VecDeque<PendingPrediction>,
    timer_armed: bool,
    cached_mode: Option<(u64, TerminalLocalEchoMode)>,
}

pub fn is_secret_prompt_line(text_left_of_cursor: &str) -> bool {
    let lower = text_left_of_cursor.to_ascii_lowercase();
    SECRET_PROMPT_TOKENS.split('|').any(|t| lower.contains(t))
}

pub fn stale_prediction_timeout(rtt_ms: Option<u32>) -> Duration {
    let ms = u64::from(rtt_ms.unwrap_or(0)).saturating_mul(4);
    Duration::from_millis(ms).max(MIN_STALE_PREDICTION_TIMEOUT)
}

fn decode_predictable_char(bytes: &[u8]) -> Option<char> {
    let bad = |&b: &u8| matches!(b, b'\r' | b'\n' | 0x03 | 0x04 | 0x09 | 0x1a | 0x1b);
    if bytes.is_empty() || bytes.len() > 4 || bytes.iter().any(bad) {
        return None;
    }
    let mut it = std::str::from_utf8(bytes).ok()?.chars();
    let ch = it.next().filter(|_| it.next().is_none())?;
    let single = matches!(ch, ' '..='~' | '\u{00A1}'..='\u{00AC}' | '\u{00AE}'..='\u{02FF}')
        || matches!(ch, '\u{0370}'..='\u{0482}' | '\u{048A}'..='\u{052F}');
    single.then_some(ch)
}

fn line_prefix_left_of_cursor<T>(term: &Term<T>) -> String {
    let (g, pt) = (term.grid(), term.grid().cursor.point);
    (0..pt.column.0.min(g.columns()))
        .map(|col| &g[pt.line][Column(col)])
        .filter(|c| !c.flags.contains(CellFlags::WIDE_CHAR_SPACER))
        .map(cell_text)
        .collect()
}

fn span(row: usize, col: usize, width: usize) -> CellSpan {
    CellSpan { row, col, width }
}

fn text_run(span: CellSpan, text: String, color: Hsla, flags: CellFlags) -> GridTextRun {
    GridTextRun {
        span,
        text,
        color,
        flags,
    }
}

impl LocalEchoPredictor {
    pub fn new(is_remote: bool, echo_reset_flag: Option<Arc<AtomicBool>>) -> Self {
        Self {
            is_remote,
            echo_reset_flag,
            ..Self::default()
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_line_confirmed(&self) -> bool {
        self.confirmed_anchor.is_some()
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    fn has_visible(&self) -> bool {
        self.pending.iter().any(|p| p.cell.visible)
    }

    pub fn visible_predictions(&self) -> Vec<PredictedCell> {
        self.pending
            .iter()
            .filter(|p| p.cell.visible)
            .map(|p| p.cell)
            .collect()
    }

    pub fn predicted_cursor(&self) -> Option<(usize, usize)> {
        self.pending
            .iter()
            .rev()
            .find(|p| p.cell.visible)
            .map(|p| (p.cell.row, p.cell.col + 1))
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.confirmed_anchor = None;
    }

    fn clear_report(&mut self, had: bool) -> bool {
        self.reset();
        had
    }

    pub(super) fn context_from_runtime(
        &mut self,
        rt: &BackendRuntime,
        host_id: HostId,
        ended: bool,
        ime_composing: bool,
    ) -> LocalEchoContext {
        let (mode, connected, rtt_ms) = match host_id {
            HostId::Local => (TerminalLocalEchoMode::Off, true, None),
            HostId::Remote(iid) => {
                let wg = rt.remote_settings_write_generation();
                if self.cached_mode.is_none_or(|(g, _)| g != wg) {
                    let m = rt
                        .remote_hosts_preferences()
                        .unwrap_or_default()
                        .terminal_local_echo;
                    self.cached_mode = Some((wg, m));
                }
                let ok = rt.is_remote_host_connected(iid);
                let mode = self
                    .cached_mode
                    .map_or(TerminalLocalEchoMode::Auto, |(_, m)| m);
                (mode, ok, ok.then(|| rt.remote_host_rtt_ms(iid)).flatten())
            }
        };
        LocalEchoContext {
            mode,
            rtt_ms,
            connected,
            ended,
            ime_composing,
        }
    }

    pub(super) fn arm_stale_timer(
        &mut self,
        rtt_ms: Option<u32>,
        now: Instant,
        rearm: bool,
    ) -> Option<Duration> {
        if rearm {
            self.timer_armed = false;
        }
        let oldest = (!self.timer_armed)
            .then(|| self.pending.iter().find(|p| p.cell.visible))
            .flatten()?;
        self.timer_armed = true;
        let age = now.saturating_duration_since(oldest.sent_at);
        Some(stale_prediction_timeout(rtt_ms).saturating_sub(age) + Duration::from_millis(25))
    }

    fn gate_and_cursor<T>(
        &mut self,
        term: &Term<T>,
        ctx: LocalEchoContext,
    ) -> Option<(usize, usize, usize)> {
        if let Some(f) = &self.echo_reset_flag
            && f.swap(false, Ordering::AcqRel)
        {
            self.reset();
        }
        let live = self.is_remote && ctx.connected && !ctx.ended;
        self.auto_enabled = match (live, ctx.mode, ctx.rtt_ms) {
            (true, TerminalLocalEchoMode::Auto, Some(r)) if r >= AUTO_ENABLE_RTT_MS => true,
            (true, TerminalLocalEchoMode::Auto, Some(r)) if r >= AUTO_DISABLE_RTT_MS => {
                self.auto_enabled
            }
            _ => false,
        };
        self.active = live && (ctx.mode == TerminalLocalEchoMode::Always || self.auto_enabled);
        let (g, m) = (term.grid(), *term.mode());
        let row = g.cursor.point.line.0;
        let blocked = !self.active
            || ctx.ime_composing
            || g.display_offset() > 0
            || m.intersects(TermMode::ALT_SCREEN | TermMode::APP_CURSOR | TermMode::MOUSE_MODE)
            || !m.contains(TermMode::SHOW_CURSOR)
            || row < 0
            || row as usize >= g.screen_lines()
            || is_secret_prompt_line(&line_prefix_left_of_cursor(term));
        if blocked {
            self.reset();
            return None;
        }
        Some((row as usize, g.cursor.point.column.0, g.columns()))
    }

    fn prune_stale(&mut self, now: Instant, rtt_ms: Option<u32>) -> bool {
        let lim = stale_prediction_timeout(rtt_ms);
        let stale = self
            .pending
            .front()
            .is_some_and(|p| now.saturating_duration_since(p.sent_at) > lim);
        if stale {
            self.reset();
        }
        stale
    }

    pub fn sync_before_render<T>(
        &mut self,
        term: &Term<T>,
        ctx: LocalEchoContext,
        now: Instant,
    ) -> bool {
        let had = self.has_visible();
        if self.gate_and_cursor(term, ctx).is_none() || self.prune_stale(now, ctx.rtt_ms) {
            return had;
        }
        had != self.has_visible()
    }

    pub fn record_input<T>(
        &mut self,
        term: &Term<T>,
        bytes: &[u8],
        ctx: LocalEchoContext,
        now: Instant,
    ) -> bool {
        let had = self.has_visible();
        let Some((row, col, cols)) = self.gate_and_cursor(term, ctx) else {
            return had;
        };
        self.prune_stale(now, ctx.rtt_ms);
        let drifted = self.pending.front().is_some_and(|p| p.cell.row != row)
            || (self.pending.is_empty()
                && self
                    .confirmed_anchor
                    .is_some_and(|(r, c)| r != row || col < c));
        if drifted {
            self.reset();
        }
        if bytes.is_empty() {
            return had != self.has_visible();
        }
        if matches!(bytes, [0x7f] | [0x08]) {
            if self.confirmed_anchor.is_some() && !self.pending.is_empty() {
                return self.pending.pop_back().is_some_and(|p| p.cell.visible) || had;
            }
            return self.clear_report(had);
        }
        let Some(ch) = decode_predictable_char(bytes) else {
            return self.clear_report(had);
        };
        let next_col = self.pending.back().map_or(col, |last| last.cell.col + 1);
        if self.pending.len() >= MAX_PENDING_PREDICTIONS || next_col + 1 >= cols {
            return had != self.has_visible();
        }
        let visible = self.confirmed_anchor.is_some();
        let cell = PredictedCell {
            row,
            col: next_col,
            ch,
            visible,
        };
        self.pending
            .push_back(PendingPrediction { cell, sent_at: now });
        visible || had != self.has_visible()
    }

    pub fn reconcile_output<T>(
        &mut self,
        term: &Term<T>,
        bytes: &[u8],
        ctx: LocalEchoContext,
        now: Instant,
    ) -> bool {
        let had = self.has_visible();
        let Some((row, col, cols)) = self.gate_and_cursor(term, ctx) else {
            return had;
        };
        let is_clear = bytes.windows(4).any(|w| w == b"\x1b[2J" || w == b"\x1b[2K")
            || bytes.windows(2).any(|w| w == b"\x1bc");
        if is_clear {
            return self.clear_report(had);
        }
        if self.pending.is_empty() {
            let ended = self
                .confirmed_anchor
                .is_some_and(|(r, c)| r != row || col < c)
                || bytes.iter().any(|&b| b == b'\n' || b == b'\r');
            if ended {
                self.reset();
            }
            return had;
        }
        if bytes.contains(&b'\n') || self.pending.front().is_some_and(|p| p.cell.row != row) {
            return self.clear_report(had);
        }
        let (g, mut matched, mut confirmed) = (term.grid(), false, false);
        while let Some(front) = self.pending.front().map(|p| p.cell) {
            if front.col >= cols || col < front.col {
                return self.clear_report(had);
            }
            if col == front.col {
                break;
            }
            let c = &g[Line(front.row as i32)][Column(front.col)];
            if cell_text(c) != front.ch || c.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                return self.clear_report(had);
            }
            self.pending.pop_front();
            matched = true;
            confirmed |= !matches!(front.ch, '*' | '•');
        }
        if matched {
            if confirmed {
                self.confirmed_anchor = Some((row, col));
                self.pending.iter_mut().for_each(|p| p.cell.visible = true);
            }
            return had || self.has_visible();
        }
        self.prune_stale(now, ctx.rtt_ms);
        had != self.has_visible()
    }

    pub(super) fn apply_overlay(
        &self,
        snap: &mut TerminalGridSnapshot,
        palette: SagePalette,
        focused: bool,
    ) {
        let visible = self.visible_predictions();
        let Some(&first) = visible.first() else {
            return;
        };
        let (row, start, end) = (first.row, first.col, first.col + visible.len());
        let text: String = visible.iter().map(|c| c.ch).collect();
        let (fill_end, mut extra_f, mut extra_t) =
            (end + usize::from(focused), Vec::new(), Vec::new());
        let clip = |s: &mut CellSpan, a: usize, b: usize| {
            let e = s.col + s.width;
            s.width = a.saturating_sub(s.col);
            (e > b).then(|| span(row, b, e - b))
        };
        snap.fills.retain_mut(|(s, c)| {
            if s.row != row || s.col + s.width <= start || s.col >= fill_end {
                return true;
            }
            extra_f.extend(clip(s, start, fill_end).map(|tail| (tail, *c)));
            s.width > 0
        });
        snap.fills.extend(extra_f);
        if focused {
            snap.fills.push((span(row, end, 1), palette.accent));
        }
        snap.texts.retain_mut(|r| {
            let c0 = r.span.col;
            if r.span.row != row || c0 + r.span.width <= start || c0 >= end {
                return true;
            }
            if r.flags.contains(CellFlags::WIDE_CHAR) || r.text.chars().count() != r.span.width {
                return false;
            }
            if let Some(tail) = clip(&mut r.span, start, end) {
                let s = r.text.chars().skip(end - c0).collect();
                extra_t.push(text_run(tail, s, r.color, r.flags));
            }
            if r.span.width > 0 {
                r.text = r.text.chars().take(r.span.width).collect();
            }
            r.span.width > 0
        });
        snap.texts.extend(extra_t);
        let style = CellFlags::UNDERLINE | CellFlags::DIM;
        snap.texts.push(text_run(
            span(row, start, end - start),
            text,
            palette.text_primary,
            style,
        ));
        snap.cursor = snap.cursor.map(|_| span(row, end, 1));
    }
}
