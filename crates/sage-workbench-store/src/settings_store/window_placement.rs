use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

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
    transaction
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS window_placement (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               x INTEGER NOT NULL,
               y INTEGER NOT NULL,
               width INTEGER NOT NULL CHECK (width >= 320 AND width <= 16384),
               height INTEGER NOT NULL CHECK (height >= 240 AND height <= 16384),
               maximized INTEGER NOT NULL CHECK (maximized IN (0, 1))
             ) STRICT;",
        )
        .db()
}

fn validate(placement: WindowPlacement) -> AppResult<WindowPlacement> {
    if !(MIN_WINDOW_WIDTH..=MAX_WINDOW_DIM).contains(&placement.width)
        || !(MIN_WINDOW_HEIGHT..=MAX_WINDOW_DIM).contains(&placement.height)
    {
        return Err(AppError::InvalidRequest(
            "window placement dimensions are out of range".into(),
        ));
    }
    Ok(placement)
}

impl SettingsStore {
    pub fn window_placement(&self) -> AppResult<Option<WindowPlacement>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .query_row(
                "SELECT x, y, width, height, maximized FROM window_placement WHERE singleton = 1",
                [],
                |row| {
                    Ok(WindowPlacement {
                        x: row.get(0)?,
                        y: row.get(1)?,
                        width: row.get(2)?,
                        height: row.get(3)?,
                        maximized: row.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()
            .db()
    }

    pub fn set_window_placement(&self, placement: WindowPlacement) -> AppResult<()> {
        let placement = validate(placement)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO window_placement (singleton, x, y, width, height, maximized)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(singleton) DO UPDATE SET
                   x = excluded.x,
                   y = excluded.y,
                   width = excluded.width,
                   height = excluded.height,
                   maximized = excluded.maximized",
                params![
                    placement.x,
                    placement.y,
                    placement.width,
                    placement.height,
                    i64::from(placement.maximized),
                ],
            )
            .db()?;
        Ok(())
    }
}
