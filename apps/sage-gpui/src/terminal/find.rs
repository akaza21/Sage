//! Bounded find-in-terminal search (`Ctrl+Shift+F`) over grid + scrollback (`T8`).

use alacritty_terminal::Term;
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags as CellFlags;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use crate::theme::SagePalette;

use super::TerminalDock;
use super::events::TerminalEventListener;

const MAX_FIND_MATCHES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalFindMatch {
    pub line: i32,
    pub start_col: usize,
    pub end_col: usize,
}

/// Finds up to `MAX_FIND_MATCHES` case-insensitive occurrences of `query` across scrollback
/// and visible grid lines.
pub fn find_in_terminal(term: &Term<TerminalEventListener>, query: &str) -> Vec<TerminalFindMatch> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_chars: Vec<char> = needle.chars().collect();
    let needle_len = needle_chars.len();
    let grid = term.grid();
    let cols = grid.columns();
    let topmost = grid.topmost_line().0;
    let bottommost = grid.bottommost_line().0;

    let mut matches = Vec::new();
    let mut chars: Vec<(usize, char)> = Vec::with_capacity(cols);
    for line_num in topmost..=bottommost {
        if matches.len() >= MAX_FIND_MATCHES {
            break;
        }
        let row = &grid[Line(line_num)];
        chars.clear();
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            for lc in ch.to_lowercase() {
                chars.push((col, lc));
            }
        }
        if chars.len() < needle_len {
            continue;
        }
        let mut i = 0;
        while i + needle_len <= chars.len() {
            if (0..needle_len).all(|k| chars[i + k].1 == needle_chars[k]) {
                let start_col = chars[i].0;
                let end_col = chars[i + needle_len - 1].0 + 1;
                matches.push(TerminalFindMatch {
                    line: line_num,
                    start_col,
                    end_col,
                });
                if matches.len() >= MAX_FIND_MATCHES {
                    break;
                }
                i += needle_len;
            } else {
                i += 1;
            }
        }
    }
    matches
}

/// Scrolls the terminal display so `target_line` is visible near the middle of the viewport.
pub fn scroll_to_find_line(term: &mut Term<TerminalEventListener>, target_line: i32) {
    let grid = term.grid();
    let screen_lines = grid.screen_lines() as i32;
    let history = grid.history_size() as i32;
    let desired_row = screen_lines / 2;
    let desired_offset = (desired_row - target_line).clamp(0, history);
    let current_offset = grid.display_offset() as i32;
    let delta = desired_offset - current_offset;
    if delta != 0 {
        term.scroll_display(Scroll::Delta(delta));
    }
}

impl TerminalDock {
    pub(super) fn open_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = true;
        self.pending_find_focus = true;
        self.pending_focus = false;
        self.refresh_find_matches(true, cx);
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find_matches.clear();
        self.find_active_idx = 0;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn refresh_find_matches(&mut self, scroll_to_first: bool, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        self.find_matches = self
            .active_tab()
            .map(|tab| find_in_terminal(&tab.term, &query))
            .unwrap_or_default();
        if self.find_matches.is_empty()
            || scroll_to_first
            || self.find_active_idx >= self.find_matches.len()
        {
            self.find_active_idx = 0;
        }
        if scroll_to_first
            && let Some(first) = self.find_matches.first().copied()
            && let Some(tab) = self.active_tab_mut()
        {
            scroll_to_find_line(&mut tab.term, first.line);
        }
        cx.notify();
    }

    /// Max-wait 120ms coalesced refresh so continuous PTY output never starves Find updates (`A6`).
    pub(super) fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.find_open || self.find_refresh_pending {
            return;
        }
        self.find_refresh_pending = true;
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.find_refresh_pending = false;
                if this.find_open {
                    this.refresh_find_matches(false, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find_matches.len();
        if total == 0 {
            return;
        }
        let next = (self.find_active_idx as isize + delta).rem_euclid(total as isize) as usize;
        self.find_active_idx = next;
        let line = self.find_matches[next].line;
        if let Some(tab) = self.active_tab_mut() {
            scroll_to_find_line(&mut tab.term, line);
        }
        cx.notify();
    }

    pub(crate) fn reorder_tab_by_id(
        &mut self,
        from_tab_id: usize,
        to_tab_id: usize,
        cx: &mut Context<Self>,
    ) {
        let key = self.active_project_key();
        if self.registry.reorder_tab(&key, from_tab_id, to_tab_id) {
            cx.notify();
        }
    }

    pub(crate) fn renaming_tab_state(
        &self,
    ) -> (
        Option<usize>,
        gpui::Entity<gpui_component::input::InputState>,
    ) {
        (self.renaming_tab, self.rename_input.clone())
    }
}

pub(super) fn render_find_bar(
    dock: &TerminalDock,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> AnyElement {
    let total = dock.find_matches.len();
    let label = if dock.find_input.read(cx).value().trim().is_empty() {
        String::new()
    } else if total == 0 {
        "0 / 0".to_owned()
    } else {
        format!("{} / {total}", dock.find_active_idx + 1)
    };

    h_flex()
        .id("term-find-bar")
        .absolute()
        .top(px(8.0))
        .right(px(12.0))
        .h(px(32.0))
        .px(px(8.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
            if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                this.close_find(window, cx);
                cx.stop_propagation();
            } else if ev.keystroke.key.eq_ignore_ascii_case("enter") {
                let delta = if ev.keystroke.modifiers.shift { -1 } else { 1 };
                this.step_find_match(delta, cx);
                cx.stop_propagation();
            }
        }))
        .child(
            Icon::new(IconName::Search)
                .size(px(12.0))
                .text_color(palette.text_muted),
        )
        .child(
            div().w(px(150.0)).child(
                Input::new(&dock.find_input)
                    .xsmall()
                    .appearance(false)
                    .bordered(false)
                    .text_size(px(12.0))
                    .p_0(),
            ),
        )
        .child(
            div()
                .min_w(px(36.0))
                .text_right()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            Button::new("term-find-prev")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::ChevronUp)
                .tooltip("Previous match")
                .on_click(cx.listener(|this, _, _, cx| this.step_find_match(-1, cx))),
        )
        .child(
            Button::new("term-find-next")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::ChevronDown)
                .tooltip("Next match")
                .on_click(cx.listener(|this, _, _, cx| this.step_find_match(1, cx))),
        )
        .child(
            Button::new("term-find-close")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Close)
                .tooltip("Close Find (Esc)")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_find(window, cx);
                })),
        )
        .into_any_element()
}
