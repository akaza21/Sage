use std::collections::HashMap;

use rusqlite::params;
use sage_core::error::{AppResult, refuse};
use sage_db::query::Query;

use super::harness_catalog::HarnessCatalogRestore;
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sage_domain::{chat::WorkbenchTab, harness::HarnessDefinition};

pub(super) fn restore_harnesses<C: HarnessCatalogRestore>(
    connection: &rusqlite::Connection,
    project_id: &str,
    tabs: &[WorkbenchTab],
    catalog: &C,
) -> AppResult<Vec<HarnessDefinition>> {
    let mut definitions = catalog.definitions();
    let chat_tab_ids: Vec<&str> = tabs
        .iter()
        .filter(|tab| tab.kind == "chat")
        .map(|tab| tab.id.as_str())
        .collect();
    if chat_tab_ids.is_empty() {
        return Ok(definitions);
    }
    let ids_json = serde_json::json!(chat_tab_ids).to_string();
    let bindings: HashMap<String, String> = connection
        .rows(
            "WITH tab_ids(id) AS (
               SELECT DISTINCT value FROM json_each(?2)
             )
             SELECT tab_ids.id, (
               SELECT s.binding_id
               FROM chat_tabs t
               JOIN agent_sessions s
                 ON s.project_id = t.project_id AND s.chat_id = t.chat_id
               LEFT JOIN chat_session_heads h
                 ON h.project_id = s.project_id AND h.chat_id = s.chat_id
               WHERE t.project_id = ?1 AND t.tab_id = tab_ids.id AND s.legacy = 0
               ORDER BY CASE WHEN s.id = h.session_id THEN 0 ELSE 1 END, s.ordinal DESC
               LIMIT 1
             ) AS binding_id
             FROM tab_ids",
            params![project_id, ids_json],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )?
        .into_iter()
        .filter_map(|(tab_id, binding)| binding.map(|binding| (tab_id, binding)))
        .collect();
    for tab_id in chat_tab_ids {
        if let Some(binding) = bindings.get(tab_id) {
            catalog.restore_binding(binding, &mut definitions);
        }
    }
    Ok(definitions)
}

pub(super) type OpenSession = (String, String, Option<String>);

pub(super) fn load_session(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: Option<&str>,
) -> AppResult<Option<OpenSession>> {
    let Some(chat_id) = chat_id else {
        return Ok(None);
    };
    let head = connection.maybe(
        "SELECT s.id,s.binding_id,s.model_id,s.state,s.legacy,s.external_session_id,
                    s.capabilities_json,s.projection_revision,c.projection_revision,
                    h.installed_revision
             FROM chat_session_heads h
             JOIN agent_sessions s
               ON s.project_id=h.project_id AND s.chat_id=h.chat_id AND s.id=h.session_id
             JOIN chats c ON c.project_id=h.project_id AND c.id=h.chat_id
             WHERE h.project_id=?1 AND h.chat_id=?2",
        params![project_id, chat_id],
        |row| {
            let state: String = row.get(3)?;
            let legacy: bool = row.get(4)?;
            let external: Option<String> = row.get(5)?;
            let capabilities: String = row.get(6)?;
            let [session, chat, installed]: [i64; 3] = [row.get(7)?, row.get(8)?, row.get(9)?];
            let started = matches!(
                state.as_str(),
                "ready" | "active" | "recovering" | "closing"
            );
            let intact = !legacy
                && (started || matches!(state.as_str(), "created" | "starting"))
                && session == chat
                && installed <= chat
                && (!started || external.is_some_and(|id| !id.is_empty()))
                && serde_json::from_str::<CapabilitySnapshotV1>(&capabilities).is_ok();
            Ok(intact.then_some((row.get(0)?, row.get(1)?, row.get(2)?)))
        },
    )?;
    head.map(|head| head.map_or_else(|| refuse("active Chat head metadata is corrupt"), Ok))
        .transpose()
}

pub(super) fn load_chat_id(
    connection: &rusqlite::Connection,
    project_id: &str,
    active_tab_id: Option<&str>,
) -> AppResult<Option<String>> {
    connection.maybe(
        "SELECT c.chat_id
             FROM chat_tabs c
             JOIN workbench_tabs t ON t.project_id=c.project_id AND t.id=c.tab_id
             JOIN chats h ON h.project_id=c.project_id AND h.id=c.chat_id
             WHERE c.project_id=?1 AND t.kind='chat'
             ORDER BY CASE WHEN c.tab_id=?2 THEN 0 ELSE 1 END,
                      h.ordinal DESC,h.id DESC
             LIMIT 1",
        params![project_id, active_tab_id],
        |row| row.get(0),
    )
}
