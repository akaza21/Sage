use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

/// Controls how agent tool turns and intermediate work render in chat transcripts,
/// matching Paseo's `chatDisplay` modes (`collapseTurns`, `collapseToolCalls`, `full`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolTurnDisplay {
    /// Fold completed turns' tool work into a single summary line (Paseo `collapseTurns`).
    #[default]
    Collapsed,
    /// Group consecutive tool calls into compact summary rows (Paseo `collapseToolCalls`).
    Grouped,
    /// Show every tool call inline without collapsing (Paseo `full`).
    Expanded,
}

impl ToolTurnDisplay {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Collapsed => "collapsed",
            Self::Grouped => "grouped",
            Self::Expanded => "expanded",
        }
    }

    fn from_str(raw: &str) -> Self {
        match raw {
            "grouped" => Self::Grouped,
            "expanded" => Self::Expanded,
            _ => Self::Collapsed,
        }
    }
}

/// Persisted Chats & Threads transcript display preferences inspired by Paseo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptDisplayPrefs {
    pub tool_turn_display: ToolTurnDisplay,
    pub hide_thinking_blocks: bool,
    pub auto_expand_reasoning: bool,
    pub collapse_completed_tool_turns: bool,
    pub show_chat_outline: bool,
}

impl Default for TranscriptDisplayPrefs {
    fn default() -> Self {
        Self {
            tool_turn_display: ToolTurnDisplay::Collapsed,
            hide_thinking_blocks: false,
            auto_expand_reasoning: false,
            collapse_completed_tool_turns: true,
            show_chat_outline: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS transcript_display_prefs (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               tool_turn_display TEXT NOT NULL
                 CHECK (tool_turn_display IN ('collapsed', 'grouped', 'expanded')),
               hide_thinking_blocks INTEGER NOT NULL CHECK (hide_thinking_blocks IN (0, 1)),
               auto_expand_reasoning INTEGER NOT NULL CHECK (auto_expand_reasoning IN (0, 1)),
               collapse_completed_tool_turns INTEGER NOT NULL
                 CHECK (collapse_completed_tool_turns IN (0, 1)),
               show_chat_outline INTEGER NOT NULL CHECK (show_chat_outline IN (0, 1))
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn transcript_display_prefs(&self) -> AppResult<TranscriptDisplayPrefs> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT tool_turn_display, hide_thinking_blocks, auto_expand_reasoning,
                        collapse_completed_tool_turns, show_chat_outline
                 FROM transcript_display_prefs WHERE singleton = 1",
                [],
                |row| {
                    let mode: String = row.get(0)?;
                    Ok(TranscriptDisplayPrefs {
                        tool_turn_display: ToolTurnDisplay::from_str(&mode),
                        hide_thinking_blocks: row.get::<_, i64>(1)? != 0,
                        auto_expand_reasoning: row.get::<_, i64>(2)? != 0,
                        collapse_completed_tool_turns: row.get::<_, i64>(3)? != 0,
                        show_chat_outline: row.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()
            .db()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_transcript_display_prefs(
        &self,
        prefs: TranscriptDisplayPrefs,
    ) -> AppResult<TranscriptDisplayPrefs> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO transcript_display_prefs(
                   singleton, tool_turn_display, hide_thinking_blocks, auto_expand_reasoning,
                   collapse_completed_tool_turns, show_chat_outline
                 ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(singleton) DO UPDATE SET
                   tool_turn_display = excluded.tool_turn_display,
                   hide_thinking_blocks = excluded.hide_thinking_blocks,
                   auto_expand_reasoning = excluded.auto_expand_reasoning,
                   collapse_completed_tool_turns = excluded.collapse_completed_tool_turns,
                   show_chat_outline = excluded.show_chat_outline",
                params![
                    prefs.tool_turn_display.as_str(),
                    i64::from(prefs.hide_thinking_blocks),
                    i64::from(prefs.auto_expand_reasoning),
                    i64::from(prefs.collapse_completed_tool_turns),
                    i64::from(prefs.show_chat_outline),
                ],
            )
            .db()?;
        Ok(prefs)
    }
}
