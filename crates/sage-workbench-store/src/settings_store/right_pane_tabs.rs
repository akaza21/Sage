use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::SettingsStore;

const MAX_CHATS: i64 = 256;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RightPaneTab {
    #[default]
    Changes,
    Artifacts,
    Terminal,
    WebPage(u64),
}

/// The tabs a chat has open beside it. A web page is named by its id in the table of browser tabs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RightPaneTabs {
    pub open: Vec<RightPaneTab>,
    pub shown: Option<RightPaneTab>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS right_pane_tabs (
               chat_id TEXT PRIMARY KEY,
               open_json TEXT NOT NULL,
               shown TEXT
             ) STRICT;",
    )
}

impl SettingsStore {
    pub fn right_pane_tabs(&self) -> AppResult<Vec<(String, RightPaneTabs)>> {
        self.read_connection().rows(
            "SELECT chat_id, open_json, shown FROM right_pane_tabs",
            [],
            |row| {
                let open: String = row.get(1)?;
                let shown: Option<String> = row.get(2)?;
                let open_values: Vec<Value> = serde_json::from_str(&open).unwrap_or_default();
                let open = open_values
                    .into_iter()
                    .filter_map(|v| serde_json::from_value::<RightPaneTab>(v).ok())
                    .collect();
                let shown = shown.map(|tab| serde_json::from_str(&tab).unwrap_or(Value::from(tab)));
                let tabs = RightPaneTabs {
                    open,
                    shown: shown.and_then(|tab| serde_json::from_value::<RightPaneTab>(tab).ok()),
                };
                Ok((row.get(0)?, tabs))
            },
        )
    }

    pub fn keep_right_pane_tabs(&self, chats: &[(String, RightPaneTabs)]) -> AppResult<()> {
        self.change(|transaction| {
            for (chat_id, tabs) in chats {
                transaction.run("DELETE FROM right_pane_tabs WHERE chat_id=?1", [chat_id])?;
                if !tabs.open.is_empty() {
                    let open = json!(tabs.open).to_string();
                    let shown = tabs.shown.map(|tab| json!(tab).to_string());
                    transaction.run(
                        "INSERT INTO right_pane_tabs(chat_id, open_json, shown) VALUES(?1, ?2, ?3)",
                        params![chat_id, open, shown],
                    )?;
                }
            }
            transaction.run(
                "DELETE FROM right_pane_tabs WHERE rowid NOT IN
                   (SELECT rowid FROM right_pane_tabs ORDER BY rowid DESC LIMIT ?1)",
                [MAX_CHATS],
            )?;
            Ok(())
        })
    }
}
