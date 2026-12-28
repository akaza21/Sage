use std::time::Duration;

use alacritty_terminal::Term;
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::Line;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex};

use crate::theme::{SagePalette, ui_px};

use super::TerminalDock;
use super::cells::line_text;
use super::events::TerminalEventListener;
use crate::ui::{ghost_icon_button, tinted_icon, words};

const MAX_FIND_MATCHES: usize = 512;
const REFRESH_PAUSE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalFindMatch {
    pub line: i32,
    pub start_col: usize,
    pub end_col: usize,
}
fn find_in_terminal(term: &Term<TerminalEventListener>, query: &str) -> Vec<TerminalFindMatch> {
    let wanted: Vec<char> = query.trim().to_lowercase().chars().collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let grid = term.grid();
    let (mut matches, mut chars) = (Vec::new(), Vec::with_capacity(grid.columns()));
    for line in grid.topmost_line().0..=grid.bottommost_line().0 {
        chars.clear();
        for (col, ch) in line_text(term, Line(line)) {
            chars.extend(ch.to_lowercase().map(|ch| (col, ch)));
        }
        let mut rest = chars.as_slice();
        while let Some(found) = rest.get(..wanted.len()) {
            if !found.iter().map(|(_, ch)| ch).eq(&wanted) {
                rest = &rest[1..];
                continue;
            }
            matches.push(TerminalFindMatch {
                line,
                start_col: found[0].0,
                end_col: found[wanted.len() - 1].0 + 1,
            });
            if matches.len() == MAX_FIND_MATCHES {
                return matches;
            }
            rest = &rest[wanted.len()..];
        }
    }
    matches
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
        self.forget_matches();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn forget_matches(&mut self) {
        self.find_matches.clear();
        self.find_active_idx = 0;
    }

    pub(super) fn refresh_find_matches(&mut self, scroll_to_first: bool, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value();
        self.found_in = self.active_tab_id();
        let tab = self.active_tab();
        self.find_matches = tab.map_or_else(Vec::new, |tab| find_in_terminal(&tab.term, &query));
        if scroll_to_first || self.find_active_idx >= self.find_matches.len() {
            self.find_active_idx = 0;
        }
        if scroll_to_first {
            self.show_active_match();
        }
        cx.notify();
    }

    fn show_active_match(&mut self) {
        if let Some(found) = self.find_matches.get(self.find_active_idx).copied()
            && let Some(tab) = self.active_tab_mut()
        {
            let grid = tab.term.grid();
            let middle = grid.screen_lines() as i32 / 2;
            let offset = (middle - found.line).clamp(0, grid.history_size() as i32);
            let by = offset - grid.display_offset() as i32;
            tab.term.scroll_display(Scroll::Delta(by));
        }
    }

    pub(super) fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.find_open || self.find_refresh_pending {
            return;
        }
        self.find_refresh_pending = true;
        cx.spawn(async move |dock, cx| {
            cx.background_executor().timer(REFRESH_PAUSE).await;
            dock.update(cx, |dock, cx| {
                dock.find_refresh_pending = false;
                if dock.find_open {
                    dock.refresh_find_matches(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find_matches.len();
        if total > 0 {
            let next = self.find_active_idx as isize + delta;
            self.find_active_idx = next.rem_euclid(total as isize) as usize;
            self.show_active_match();
            cx.notify();
        }
    }

    pub(crate) fn reorder_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        if self
            .registry
            .reorder_tab_for_host(host_id, &project, from, to)
        {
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
        .child(tinted_icon(IconName::Search, 12.0, palette.text_muted))
        .child(
            div().w(px(150.0)).child(
                Input::new(&dock.find_input)
                    .xsmall()
                    .appearance(false)
                    .bordered(false)
                    .text_size(ui_px(12.0))
                    .p_0(),
            ),
        )
        .child(
            words(11.0, palette.text_muted, label)
                .min_w(px(36.0))
                .text_right(),
        )
        .child(
            ghost_icon_button("term-find-prev", IconName::ChevronUp, "Previous match")
                .on_click(cx.listener(|this, _, _, cx| this.step_find_match(-1, cx))),
        )
        .child(
            ghost_icon_button("term-find-next", IconName::ChevronDown, "Next match")
                .on_click(cx.listener(|this, _, _, cx| this.step_find_match(1, cx))),
        )
        .child(
            ghost_icon_button("term-find-close", IconName::Close, "Close Find (Esc)").on_click(
                cx.listener(|this, _, window, cx| {
                    this.close_find(window, cx);
                }),
            ),
        )
        .into_any_element()
}
