use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags as CellFlags};
use gpui::{Pixels, Point, Size, Window, font, point, px};
use sage_terminal::{MAX_COLUMNS, MAX_ROWS};
use sage_workbench_store::EditorValue;

use crate::state::WorkbenchState;
use crate::theme::MONO_FONT_FAMILY;

pub(super) const VIEWPORT_PAD_X: f32 = 12.0;
pub(super) const VIEWPORT_PAD_Y: f32 = 10.0;

const DEFAULT_FONT_SIZE: f32 = 12.5;
const FALLBACK_CELL_WIDTH: f32 = 7.5;

#[derive(Clone, Copy)]
pub(super) struct CellMetrics {
    pub(super) font_size: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

impl CellMetrics {
    pub(super) fn read(state: &WorkbenchState, window: &Window) -> Self {
        let base_font_size = match state.editor_settings.get("terminal.fontSize") {
            Some(EditorValue::Int(size)) => (*size as f32).clamp(11.0, 18.0),
            _ => DEFAULT_FONT_SIZE,
        };
        let font_size = (base_font_size * crate::theme::active_ui_zoom_factor()).clamp(9.0, 28.0);
        let text = window.text_system();
        let mono = text.resolve_font(&font(MONO_FONT_FAMILY));
        let width = text.advance(mono, px(font_size), 'M');
        let width = width.ok().map(|size| f32::from(size.width));
        Self {
            font_size,
            width: width
                .filter(|width| (4.0..=24.0).contains(width))
                .unwrap_or(FALLBACK_CELL_WIDTH),
            height: (font_size * 1.44).round().max(16.0),
        }
    }

    pub(super) fn cursor_place<T>(self, term: &Term<T>) -> Point<Pixels> {
        let grid = term.grid();
        let at = grid.cursor.point;
        let row = (at.line.0 + grid.display_offset() as i32).max(0) as f32;
        point(
            px(VIEWPORT_PAD_X + at.column.0 as f32 * self.width),
            px(VIEWPORT_PAD_Y + row * self.height),
        )
    }

    pub(super) fn grid_in(self, area: Size<Pixels>) -> GridSize {
        let width = f32::from(area.width) - VIEWPORT_PAD_X * 2.0;
        let height = f32::from(area.height) - VIEWPORT_PAD_Y * 2.0;
        GridSize {
            cols: ((width / self.width) as u16).clamp(20, MAX_COLUMNS),
            rows: ((height / self.height) as u16).clamp(4, MAX_ROWS),
        }
    }
}

const DARK_ANSI: [u32; 16] = [
    0x4b4e57, 0xef6d67, 0x7aae66, 0xe5c07b, 0x4c9df3, 0xc678dd, 0x56b6c2, 0xdcdbd4, 0x6c6b65,
    0xff8a80, 0x98cf84, 0xf3c949, 0x75b4f7, 0xd2a8ff, 0x76e3ea, 0xeeede6,
];
const LIGHT_ANSI: [u32; 16] = [
    0x1f2328, 0xb82e2b, 0x256d34, 0x9a6700, 0x2563eb, 0x8250df, 0x1b7c83, 0x57606a, 0x5c606a,
    0xd1242f, 0x116329, 0x7d4e00, 0x1d4ed8, 0x6639ba, 0x136a70, 0x111114,
];

pub(super) fn indexed_color(index: u8, is_dark: bool) -> u32 {
    let grey = |level: u32| (level << 16) | (level << 8) | level;
    let level = |step: u8| match step {
        0 => 0,
        _ => 55 + u32::from(step) * 40,
    };
    match index {
        0..=15 if is_dark => DARK_ANSI[usize::from(index)],
        0..=15 => LIGHT_ANSI[usize::from(index)],
        16..=231 => {
            let step = index - 16;
            (level(step / 36) << 16) | (level(step % 36 / 6) << 8) | level(step % 6)
        }
        232.. => grey(8 + u32::from(index - 232) * 10),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct GridSize {
    pub(super) cols: u16,
    pub(super) rows: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

pub(super) fn cell_text(cell: &Cell) -> char {
    if cell.c == '\0' { ' ' } else { cell.c }
}

pub(super) fn line_text<T>(term: &Term<T>, line: Line) -> impl Iterator<Item = (usize, char)> {
    let row = &term.grid()[line];
    let cells = (0..term.columns()).map(|col| (col, &row[Column(col)]));
    cells
        .filter(|(_, cell)| !cell.flags.contains(CellFlags::WIDE_CHAR_SPACER))
        .map(|(col, cell)| (col, cell_text(cell)))
}
