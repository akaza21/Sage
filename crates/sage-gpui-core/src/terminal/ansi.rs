use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags as CellFlags};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor};
use gpui::{Hsla, rgb};

use crate::theme::SagePalette;

use super::cells::{cell_text, indexed_color};
use super::events::TerminalEventListener;
use super::find::TerminalFindMatch;

pub(super) const SCROLLBACK_HISTORY: usize = 10_000;

#[derive(Clone, Copy)]
pub(super) struct CellSpan {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) width: usize,
}

impl CellSpan {
    fn reaches(self, col: usize) -> bool {
        self.col + self.width == col
    }
}

pub(super) struct GridTextRun {
    pub(super) span: CellSpan,
    pub(super) text: String,
    pub(super) color: Hsla,
    pub(super) flags: CellFlags,
}

#[derive(Default)]
pub(super) struct TerminalGridSnapshot {
    pub(super) fills: Vec<(CellSpan, Hsla)>,
    pub(super) texts: Vec<GridTextRun>,
    pub(super) cursor: Option<CellSpan>,
}

fn cell_width(cell: &Cell) -> usize {
    1 + usize::from(cell.flags.contains(CellFlags::WIDE_CHAR))
}

pub(super) fn extract_grid_snapshot(
    term: &Term<TerminalEventListener>,
    palette: SagePalette,
    focused: bool,
    find_matches: &[TerminalFindMatch],
    find_active_idx: usize,
) -> TerminalGridSnapshot {
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    let offset = grid.display_offset() as i32;
    let selection = term.selection.as_ref().and_then(|sel| sel.to_range(term));
    let shown_flags = CellFlags::BOLD_ITALIC
        | CellFlags::UNDERLINE
        | CellFlags::STRIKEOUT
        | CellFlags::DIM
        | CellFlags::WIDE_CHAR;

    let at = grid.cursor.point;
    let cursor = usize::try_from(at.line.0 + offset).ok();
    let cursor = cursor.filter(|row| *row < rows && term.mode().contains(TermMode::SHOW_CURSOR));
    let cursor = cursor.map(|row| {
        let col = at.column.min(grid.last_column());
        CellSpan {
            row,
            col: col.0,
            width: cell_width(&grid[at.line][col]),
        }
    });

    let mut snapshot = TerminalGridSnapshot {
        cursor,
        ..Default::default()
    };
    for row in 0..rows {
        let line = Line(row as i32 - offset);
        let is_found = |found: &&(usize, &TerminalFindMatch)| found.1.line == line.0;
        let found: Vec<_> = find_matches
            .iter()
            .enumerate()
            .filter(|found| is_found(&found))
            .collect();
        let (mut fill, mut text) = (None::<(CellSpan, Hsla)>, None::<GridTextRun>);
        for col in 0..cols {
            let cell = &grid[line][Column(col)];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            let span = CellSpan {
                row,
                col,
                width: cell_width(cell),
            };
            let is_cursor =
                focused && cursor.is_some_and(|cursor| (cursor.row, cursor.col) == (row, col));
            let mark = if is_cursor {
                Mark::Cursor
            } else if selection.is_some_and(|sel| sel.contains(Point::new(line, Column(col)))) {
                Mark::Selected
            } else {
                Mark::None
            };
            let hit = found
                .iter()
                .find(|(_, found)| (found.start_col..found.end_col).contains(&col));
            let hit = hit.map(|(index, _)| *index == find_active_idx);
            let (color, background) = cell_colors(cell, palette, mark, hit);

            match (&mut fill, background) {
                (Some((last, color)), Some(background))
                    if *color == background && last.reaches(col) =>
                {
                    last.width += span.width;
                }
                (fill, background) => {
                    let next = background.map(|background| (span, background));
                    snapshot.fills.extend(std::mem::replace(fill, next));
                }
            }

            let mut flags = cell.flags & shown_flags;
            flags.set(CellFlags::DIM, flags.contains(CellFlags::DIM) && !is_cursor);
            let ch = cell_text(cell);
            let marks = cell.zerowidth().into_iter().flatten().copied();
            let is_blank = ch == ' '
                && cell.zerowidth().is_none_or(<[char]>::is_empty)
                && !flags.intersects(CellFlags::UNDERLINE | CellFlags::STRIKEOUT);
            match &mut text {
                Some(last)
                    if !is_blank
                        && span.width == 1
                        && last.span.reaches(col)
                        && (last.color, last.flags) == (color, flags) =>
                {
                    last.text.push(ch);
                    last.text.extend(marks);
                    last.span.width += 1;
                }
                text => {
                    let next = (!is_blank).then(|| GridTextRun {
                        span,
                        text: std::iter::once(ch).chain(marks).collect(),
                        color,
                        flags,
                    });
                    snapshot.texts.extend(std::mem::replace(text, next));
                }
            }
        }
        snapshot.fills.extend(fill);
        snapshot.texts.extend(text);
    }
    snapshot
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Selected,
    Cursor,
}

fn cell_colors(
    cell: &Cell,
    palette: SagePalette,
    mark: Mark,
    is_active_hit: Option<bool>,
) -> (Hsla, Option<Hsla>) {
    let alpha = |dark: f32, light: f32| if palette.is_dark { dark } else { light };
    let mut color = ansi_color(cell.fg, palette).unwrap_or(match cell.fg {
        AnsiColor::Named(NamedColor::Background) => palette.card,
        _ => palette.text_primary,
    });
    let mut background = ansi_color(cell.bg, palette).or(match cell.bg {
        AnsiColor::Named(NamedColor::Background) => None,
        _ => Some(palette.text_primary),
    });
    if cell.flags.contains(CellFlags::INVERSE) {
        let behind = background.replace(color);
        color = behind.unwrap_or(palette.card);
    }
    if cell.flags.contains(CellFlags::HIDDEN) {
        color = background.unwrap_or(palette.card);
    }
    if let Some(is_active) = is_active_hit {
        let alpha = if is_active {
            color = palette.text_primary;
            alpha(0.55, 0.45)
        } else {
            alpha(0.26, 0.22)
        };
        background = Some(palette.warning.opacity(alpha));
    }
    match mark {
        Mark::None => (color, background),
        Mark::Selected => (color, Some(palette.accent.opacity(alpha(0.34, 0.24)))),
        Mark::Cursor => (palette.text_inverse, Some(palette.accent)),
    }
}

fn ansi_color(color: AnsiColor, palette: SagePalette) -> Option<Hsla> {
    const FIRST_DIM: usize = NamedColor::DimBlack as usize;
    const LAST_DIM: usize = NamedColor::DimWhite as usize;
    let index = match color {
        AnsiColor::Named(
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Background,
        ) => return None,
        AnsiColor::Named(NamedColor::DimForeground) => return Some(palette.text_muted),
        AnsiColor::Named(named) => match named as usize {
            dim @ FIRST_DIM..=LAST_DIM => (dim - FIRST_DIM) as u8,
            index => index.min(15) as u8,
        },
        AnsiColor::Indexed(index) => index,
        AnsiColor::Spec(color) => {
            let [r, g, b] = [color.r, color.g, color.b].map(u32::from);
            return Some(rgb((r << 16) | (g << 8) | b).into());
        }
    };
    Some(rgb(indexed_color(index, palette.is_dark)).into())
}
