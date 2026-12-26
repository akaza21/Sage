use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;
use crate::named::Named;

const ROW: SingleRow = SingleRow {
    table: "transcript_display_prefs",
    columns: &[
        "tool_turn_display",
        "hide_thinking_blocks",
        "auto_expand_reasoning",
        "collapse_completed_tool_turns",
        "show_chat_outline",
    ],
};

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
    connection.script(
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
}

impl SettingsStore {
    pub fn transcript_display_prefs(&self) -> AppResult<TranscriptDisplayPrefs> {
        let stored = ROW.read(&self.read_connection(), |row| {
            let Named(tool_turn_display) = row.get(0)?;
            Ok(TranscriptDisplayPrefs {
                tool_turn_display,
                hide_thinking_blocks: row.get(1)?,
                auto_expand_reasoning: row.get(2)?,
                collapse_completed_tool_turns: row.get(3)?,
                show_chat_outline: row.get(4)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_transcript_display_prefs(
        &self,
        prefs: TranscriptDisplayPrefs,
    ) -> AppResult<TranscriptDisplayPrefs> {
        ROW.save(
            &self.lock(),
            params![
                Named(prefs.tool_turn_display),
                prefs.hide_thinking_blocks,
                prefs.auto_expand_reasoning,
                prefs.collapse_completed_tool_turns,
                prefs.show_chat_outline,
            ],
        )?;
        Ok(prefs)
    }
}
