//! `alacritty_terminal` cell-grid snapshot extraction (`T6`), ANSI 16/256/truecolor mapping,
//! selection/find-match highlights, and cursor state (`T2`, `T8`, `T9`).

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags as CellFlags};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb as AnsiRgb};
use gpui::{Hsla, rgb};

use crate::theme::SagePalette;

use super::events::TerminalEventListener;
use super::find::TerminalFindMatch;

/// Bounded scrollback history (`T9`: 10,000 lines matching Zed/OpenCode; lazily allocated per tab,
/// capped globally at `MAX_TERMINAL_TABS = 8` / `MAX_TERMINALS_PER_PROJECT = 4`).
pub(super) const SCROLLBACK_HISTORY: usize = 10_000;

pub(super) const DARK_ANSI: [u32; 16] = [
    0x4b4e57, 0xef6d67, 0x7aae66, 0xe5c07b, 0x4c9df3, 0xc678dd, 0x56b6c2, 0xdcdbd4, 0x6c6b65,
    0xff8a80, 0x98cf84, 0xf3c949, 0x75b4f7, 0xd2a8ff, 0x76e3ea, 0xeeede6,
];
pub(super) const LIGHT_ANSI: [u32; 16] = [
    0x1f2328, 0xb82e2b, 0x256d34, 0x9a6700, 0x2563eb, 0x8250df, 0x1b7c83, 0x57606a, 0x5c606a,
    0xd1242f, 0x116329, 0x7d4e00, 0x1d4ed8, 0x6639ba, 0x136a70, 0x111114,
];

#[derive(Clone, Copy)]
pub(super) struct TermDimensions {
    pub(super) cols: usize,
    pub(super) rows: usize,
}

impl Dimensions for TermDimensions {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Copy)]
pub(super) struct VisibleCursor {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) wide: bool,
}

#[derive(Clone, Copy)]
pub(super) struct GridBgRect {
    pub(super) row: usize,
    pub(super) start_col: usize,
    pub(super) col_span: usize,
    pub(super) color: Hsla,
}

#[derive(Clone)]
pub(super) struct GridTextRun {
    pub(super) row: usize,
    pub(super) start_col: usize,
    pub(super) text: String,
    pub(super) fg: Hsla,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strikeout: bool,
    pub(super) dim: bool,
    pub(super) wide: bool,
}

pub(super) struct TerminalGridSnapshot {
    pub(super) bg_rects: Vec<GridBgRect>,
    pub(super) text_runs: Vec<GridTextRun>,
    pub(super) cursor: Option<VisibleCursor>,
    pub(super) display_offset: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct RunAttrs {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strikeout: bool,
    dim: bool,
    wide: bool,
}

pub(super) fn extract_grid_snapshot(
    term: &Term<TerminalEventListener>,
    palette: SagePalette,
    focused: bool,
    find_matches: &[TerminalFindMatch],
    find_active_idx: usize,
) -> TerminalGridSnapshot {
    let grid = term.grid();
    let cols = grid.columns();
    let screen_lines = grid.screen_lines();
    let display_offset = grid.display_offset();
    let topmost = grid.topmost_line().0;
    let selection_range = term.selection.as_ref().and_then(|sel| sel.to_range(term));

    let cursor_point = grid.cursor.point;
    let cursor_screen_row = cursor_point.line.0 + display_offset as i32;
    let cursor_visible = term.mode().contains(TermMode::SHOW_CURSOR)
        && (0..screen_lines as i32).contains(&cursor_screen_row);
    let cursor = cursor_visible.then(|| {
        let row = cursor_screen_row as usize;
        let col = cursor_point.column.0.min(cols.saturating_sub(1));
        let wide = grid[cursor_point.line][Column(col)]
            .flags
            .contains(CellFlags::WIDE_CHAR);
        VisibleCursor { row, col, wide }
    });

    let mut bg_rects: Vec<GridBgRect> = Vec::new();
    let mut text_runs: Vec<GridTextRun> = Vec::new();

    for row_idx in 0..screen_lines {
        let line_num = row_idx as i32 - display_offset as i32;
        if line_num < topmost {
            continue;
        }
        let line = Line(line_num);
        let row = &grid[line];
        let cursor_col = cursor.filter(|c| c.row == row_idx).map(|c| c.col);

        let mut cur_bg: Option<GridBgRect> = None;
        let mut cur_run: Option<(RunAttrs, GridTextRun, usize)> = None;

        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            let wide = cell.flags.contains(CellFlags::WIDE_CHAR);
            let span = if wide { 2 } else { 1 };
            let is_focused_cursor = focused && cursor_col == Some(col);
            let is_selected =
                selection_range.is_some_and(|r| r.contains(Point::new(line, Column(col))));
            let find_hit = find_match_state(find_matches, find_active_idx, line_num, col);

            let (fg, bg) =
                resolve_cell_colors(cell, palette, is_focused_cursor, is_selected, find_hit);

            // Batch contiguous equal-color background rects.
            if let Some(bg_color) = bg {
                match cur_bg.as_mut() {
                    Some(rect)
                        if rect.color == bg_color && rect.start_col + rect.col_span == col =>
                    {
                        rect.col_span += span;
                    }
                    _ => {
                        if let Some(prev) = cur_bg.replace(GridBgRect {
                            row: row_idx,
                            start_col: col,
                            col_span: span,
                            color: bg_color,
                        }) {
                            bg_rects.push(prev);
                        }
                    }
                }
            } else if let Some(prev) = cur_bg.take() {
                bg_rects.push(prev);
            }

            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            let needs_glyph = ch != ' '
                || cell
                    .flags
                    .intersects(CellFlags::UNDERLINE | CellFlags::STRIKEOUT);
            if !needs_glyph {
                if let Some((_, run, _)) = cur_run.take() {
                    text_runs.push(run);
                }
                continue;
            }

            let attrs = RunAttrs {
                fg,
                bold: cell.flags.contains(CellFlags::BOLD),
                italic: cell.flags.contains(CellFlags::ITALIC),
                underline: cell.flags.contains(CellFlags::UNDERLINE),
                strikeout: cell.flags.contains(CellFlags::STRIKEOUT),
                dim: cell.flags.contains(CellFlags::DIM) && !is_focused_cursor,
                wide,
            };

            // Keep wide characters in individual runs so `force_width = 2 * cell_width` aligns cleanly.
            let can_extend = !wide
                && cur_run
                    .as_ref()
                    .is_some_and(|(a, _, next_col)| *a == attrs && *next_col == col);
            if can_extend {
                if let Some((_, run, next_col)) = cur_run.as_mut() {
                    run.text.push(ch);
                    *next_col = col + span;
                }
            } else {
                if let Some((_, run, _)) = cur_run.take() {
                    text_runs.push(run);
                }
                let mut text = String::with_capacity(if wide { 4 } else { 16 });
                text.push(ch);
                cur_run = Some((
                    attrs,
                    GridTextRun {
                        row: row_idx,
                        start_col: col,
                        text,
                        fg: attrs.fg,
                        bold: attrs.bold,
                        italic: attrs.italic,
                        underline: attrs.underline,
                        strikeout: attrs.strikeout,
                        dim: attrs.dim,
                        wide,
                    },
                    col + span,
                ));
            }
        }

        if let Some(prev) = cur_bg {
            bg_rects.push(prev);
        }
        if let Some((_, run, _)) = cur_run {
            text_runs.push(run);
        }
    }

    TerminalGridSnapshot {
        bg_rects,
        text_runs,
        cursor,
        display_offset,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindHit {
    None,
    Match,
    Active,
}

fn find_match_state(
    matches: &[TerminalFindMatch],
    active_idx: usize,
    line_num: i32,
    col: usize,
) -> FindHit {
    if matches.is_empty() {
        return FindHit::None;
    }
    let mut hit = FindHit::None;
    for (idx, m) in matches.iter().enumerate() {
        if m.line == line_num && col >= m.start_col && col < m.end_col {
            if idx == active_idx {
                return FindHit::Active;
            }
            hit = FindHit::Match;
        }
    }
    hit
}

fn resolve_cell_colors(
    cell: &Cell,
    palette: SagePalette,
    is_focused_cursor: bool,
    is_selected: bool,
    find_hit: FindHit,
) -> (Hsla, Option<Hsla>) {
    let flags = cell.flags;
    let mut fg = resolve_ansi_color(cell.fg, palette, false).unwrap_or(palette.text_primary);
    let mut bg = resolve_ansi_color(cell.bg, palette, true);

    if flags.contains(CellFlags::INVERSE) {
        let eff_bg = bg.unwrap_or(palette.card);
        bg = Some(fg);
        fg = eff_bg;
    }
    if flags.contains(CellFlags::HIDDEN) {
        fg = bg.unwrap_or(palette.card);
    }
    match find_hit {
        FindHit::Active => {
            bg = Some(
                palette
                    .warning
                    .opacity(if palette.is_dark { 0.55 } else { 0.45 }),
            );
            fg = palette.text_primary;
        }
        FindHit::Match => {
            bg = Some(
                palette
                    .warning
                    .opacity(if palette.is_dark { 0.26 } else { 0.22 }),
            );
        }
        FindHit::None => {}
    }
    if is_selected && !is_focused_cursor {
        let alpha = if palette.is_dark { 0.34 } else { 0.24 };
        bg = Some(palette.accent.opacity(alpha));
    }
    if is_focused_cursor {
        fg = palette.text_inverse;
        bg = Some(palette.accent);
    }
    (fg, bg)
}

pub(super) fn extract_visible_text(term: &Term<TerminalEventListener>) -> String {
    let grid = term.grid();
    let cols = grid.columns();
    let screen_lines = grid.screen_lines();
    let display_offset = grid.display_offset();
    let topmost = grid.topmost_line().0;

    let mut lines = Vec::with_capacity(screen_lines);
    for row_idx in 0..screen_lines {
        let line_num = row_idx as i32 - display_offset as i32;
        if line_num < topmost {
            continue;
        }
        let row = &grid[Line(line_num)];
        let mut line = String::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            line.push(if cell.c == '\0' { ' ' } else { cell.c });
        }
        lines.push(line.trim_end().to_owned());
    }

    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

fn resolve_ansi_color(color: AnsiColor, palette: SagePalette, is_bg: bool) -> Option<Hsla> {
    let table = if palette.is_dark {
        &DARK_ANSI
    } else {
        &LIGHT_ANSI
    };
    match color {
        AnsiColor::Named(NamedColor::Foreground | NamedColor::BrightForeground) => {
            if is_bg {
                Some(palette.text_primary)
            } else {
                None
            }
        }
        AnsiColor::Named(NamedColor::Background) => {
            if is_bg {
                None
            } else {
                Some(palette.card)
            }
        }
        AnsiColor::Named(NamedColor::DimForeground) => Some(palette.text_muted),
        AnsiColor::Named(named) => {
            let idx = (named as usize).min(15);
            let mapped = match named {
                NamedColor::DimBlack => 0,
                NamedColor::DimRed => 1,
                NamedColor::DimGreen => 2,
                NamedColor::DimYellow => 3,
                NamedColor::DimBlue => 4,
                NamedColor::DimMagenta => 5,
                NamedColor::DimCyan => 6,
                NamedColor::DimWhite => 7,
                _ => idx,
            };
            Some(rgb(table[mapped]).into())
        }
        AnsiColor::Spec(AnsiRgb { r, g, b }) => {
            Some(rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into())
        }
        AnsiColor::Indexed(idx @ 0..=15) => Some(rgb(table[usize::from(idx)]).into()),
        AnsiColor::Indexed(idx @ 16..=231) => {
            let n = idx - 16;
            let lvl = |v: u8| {
                if v == 0 {
                    0_u32
                } else {
                    55 + u32::from(v) * 40
                }
            };
            Some(rgb((lvl(n / 36) << 16) | (lvl((n % 36) / 6) << 8) | lvl(n % 6)).into())
        }
        AnsiColor::Indexed(idx) => {
            let g = 8 + u32::from(idx - 232) * 10;
            Some(rgb((g << 16) | (g << 8) | g).into())
        }
    }
}
