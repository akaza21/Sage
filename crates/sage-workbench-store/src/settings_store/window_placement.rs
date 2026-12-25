use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "window_placement",
    columns: &["x", "y", "width", "height", "maximized"],
};

pub(super) const MIN_WINDOW_WIDTH: u32 = 320;
pub(super) const MIN_WINDOW_HEIGHT: u32 = 240;
pub(super) const MAX_WINDOW_DIM: u32 = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

pub(super) fn migrate(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.script(
        "CREATE TABLE IF NOT EXISTS window_placement (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               x INTEGER NOT NULL,
               y INTEGER NOT NULL,
               width INTEGER NOT NULL CHECK (width >= 320 AND width <= 16384),
               height INTEGER NOT NULL CHECK (height >= 240 AND height <= 16384),
               maximized INTEGER NOT NULL CHECK (maximized IN (0, 1))
             ) STRICT;",
    )
}

impl SettingsStore {
    pub fn window_placement(&self) -> AppResult<Option<WindowPlacement>> {
        ROW.read(&self.lock(), |row| {
            Ok(WindowPlacement {
                x: row.get(0)?,
                y: row.get(1)?,
                width: row.get(2)?,
                height: row.get(3)?,
                maximized: row.get(4)?,
            })
        })
    }

    pub fn set_window_placement(&self, placement: WindowPlacement) -> AppResult<()> {
        let WindowPlacement {
            x,
            y,
            width,
            height,
            maximized,
        } = placement;
        if !(MIN_WINDOW_WIDTH..=MAX_WINDOW_DIM).contains(&width)
            || !(MIN_WINDOW_HEIGHT..=MAX_WINDOW_DIM).contains(&height)
        {
            return Err(AppError::InvalidRequest(
                "window placement dimensions are out of range".into(),
            ));
        }
        ROW.save(&self.lock(), params![x, y, width, height, maximized])
    }
}
