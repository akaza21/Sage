//! `alacritty_terminal` viewport extraction, ANSI 16/256/truecolor mapping, and cursor state.

use std::ops::Range;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags as CellFlags};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb as AnsiRgb};
use gpui::{
    FontStyle, FontWeight, HighlightStyle, Hsla, StrikethroughStyle, UnderlineStyle, px, rgb,
};

use crate::theme::SagePalette;

use super::events::TerminalEventListener;

/// Strictly bounded scrollback history per `AGENTS.md`.
pub(super) const SCROLLBACK_HISTORY: usize = 2_000;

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

pub(super) type StyledLine = (String, Vec<(Range<usize>, HighlightStyle)>);

#[derive(Clone, Copy)]
pub(super) struct VisibleCursor {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) wide: bool,
}

pub(super) struct TerminalSnapshot {
    pub(super) rows: Vec<StyledLine>,
    pub(super) cursor: Option<VisibleCursor>,
    pub(super) display_offset: usize,
}

pub(super) fn extract_viewport(
    term: &Term<TerminalEventListener>,
    palette: SagePalette,
    focused: bool,
) -> TerminalSnapshot {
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

    let mut rows = Vec::with_capacity(screen_lines);
    for row_idx in 0..screen_lines {
        let line_num = row_idx as i32 - display_offset as i32;
        if line_num < topmost {
            rows.push((String::new(), Vec::new()));
            continue;
        }
        let line = Line(line_num);
        let row = &grid[line];
        let cursor_col = cursor.filter(|c| c.row == row_idx).map(|c| c.col);
        let mut last_col = (0..cols)
            .rev()
            .find(|&c| {
                cell_has_visual_content(&row[Column(c)])
                    || selection_range.is_some_and(|r| r.contains(Point::new(line, Column(c))))
            })
            .map_or(0, |c| c + 1);
        if focused && let Some(col) = cursor_col {
            last_col = last_col.max((col + 1).min(cols));
        }

        let mut text = String::with_capacity(last_col);
        let mut highlights = Vec::new();
        let mut active_run: Option<(usize, HighlightStyle)> = None;

        for col in 0..last_col {
            let cell = &row[Column(col)];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            let is_focused_cursor = focused && cursor_col == Some(col);
            let is_selected =
                selection_range.is_some_and(|r| r.contains(Point::new(line, Column(col))));
            let style = cell_highlight_style(cell, palette, is_focused_cursor, is_selected);
            let pos = text.len();

            match active_run {
                Some((start, prev)) if prev != style => {
                    push_highlight(&mut highlights, start..pos, prev);
                    active_run = Some((pos, style));
                }
                None => active_run = Some((pos, style)),
                _ => {}
            }

            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            text.push(ch);
        }

        if let Some((start, style)) = active_run {
            push_highlight(&mut highlights, start..text.len(), style);
        }
        rows.push((text, highlights));
    }

    TerminalSnapshot {
        rows,
        cursor,
        display_offset,
    }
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

fn cell_has_visual_content(cell: &Cell) -> bool {
    !matches!(cell.c, ' ' | '\0')
        || !matches!(cell.bg, AnsiColor::Named(NamedColor::Background))
        || cell
            .flags
            .intersects(CellFlags::INVERSE | CellFlags::UNDERLINE | CellFlags::STRIKEOUT)
}

fn cell_highlight_style(
    cell: &Cell,
    palette: SagePalette,
    is_focused_cursor: bool,
    is_selected: bool,
) -> HighlightStyle {
    let flags = cell.flags;
    let mut fg = resolve_ansi_color(cell.fg, palette, false);
    let mut bg = resolve_ansi_color(cell.bg, palette, true);

    if flags.contains(CellFlags::INVERSE) {
        let eff_fg = fg.unwrap_or(palette.text_primary);
        let eff_bg = bg.unwrap_or(palette.card);
        fg = Some(eff_bg);
        bg = Some(eff_fg);
    }
    if flags.contains(CellFlags::HIDDEN) {
        fg = Some(bg.unwrap_or(palette.card));
    }
    if is_selected && !is_focused_cursor {
        let alpha = if palette.is_dark { 0.34 } else { 0.24 };
        bg = Some(palette.accent.opacity(alpha));
    }
    if is_focused_cursor {
        fg = Some(palette.text_inverse);
        bg = Some(palette.accent);
    }

    HighlightStyle {
        color: fg,
        font_weight: flags.contains(CellFlags::BOLD).then_some(FontWeight::BOLD),
        font_style: flags
            .contains(CellFlags::ITALIC)
            .then_some(FontStyle::Italic),
        background_color: bg,
        underline: flags
            .contains(CellFlags::UNDERLINE)
            .then_some(UnderlineStyle {
                thickness: px(1.0),
                color: fg,
                wavy: false,
            }),
        strikethrough: flags
            .contains(CellFlags::STRIKEOUT)
            .then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: fg,
            }),
        fade_out: (flags.contains(CellFlags::DIM) && !is_focused_cursor).then_some(0.35),
    }
}

fn push_highlight(
    out: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: HighlightStyle,
) {
    if !range.is_empty() && style != HighlightStyle::default() {
        out.push((range, style));
    }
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
