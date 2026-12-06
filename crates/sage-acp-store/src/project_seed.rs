use std::path::Path;

use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_project::{conservative_overlap_key, persisted_path_text};
use uuid::Uuid;

use sage_acp_core::chat_title::{ChatTitleSource, SIDE_CHAT_ID_PREFIX, placeholder_chat_title};

pub fn insert_project_row(
    transaction: &Transaction<'_>,
    project_id: &str,
    name: &str,
    now: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES (?1,?2,?3,?3,?3)",
            params![project_id, name, now],
        )
        .db()?;
    Ok(())
}

pub fn insert_root(
    transaction: &Transaction<'_>,
    project_id: &str,
    root_id: &str,
    canonical: &Path,
    ordinal: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT INTO project_roots
         (id, project_id, absolute_path, canonical_key, ordinal)
         VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                root_id,
                project_id,
                persisted_path_text(canonical)?,
                conservative_overlap_key(canonical),
                ordinal
            ],
        )
        .db()?;
    Ok(())
}

pub fn seed_empty_project(
    transaction: &Transaction<'_>,
    project_id: &str,
    root_id: Option<&str>,
    now: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT INTO acp_project_usage(project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision) VALUES (?1,0,0,0,0,0,0,0)",
            [project_id],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO project_layouts(project_id,active_tab_id,selected_root_id,selected_relative_path,updated_at) VALUES (?1,NULL,?2,NULL,?3)",
            params![project_id, root_id, now],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO app_state(singleton,active_project_id,updated_at) VALUES (1,?1,?2) ON CONFLICT(singleton) DO UPDATE SET active_project_id=excluded.active_project_id,updated_at=excluded.updated_at",
            params![project_id, now],
        )
        .db()?;
    Ok(())
}

pub fn active_project_in(transaction: &Transaction<'_>) -> AppResult<Option<String>> {
    Ok(transaction
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .flatten())
}

pub fn insert_chat_records(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    title: &str,
    metadata_json: &str,
    now: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at,title_source)
             VALUES (?1,?2,(SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?2),?3,0,?4,?4,?5)",
            params![
                chat_id,
                project_id,
                title,
                now,
                ChatTitleSource::Default.as_str()
            ],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,pinned,dirty,status,metadata_json,created_at,updated_at)
             VALUES (?1,?2,'chat',?3,(SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?2),0,0,'idle',?4,?5,?5)",
            params![chat_id, project_id, title, metadata_json, now],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at) VALUES (?1,?2,?2,?3)",
            params![project_id, chat_id, now],
        )
        .db()?;
    Ok(())
}

pub fn seed_chat_in(
    transaction: &Transaction<'_>,
    project_id: &str,
    parent: Option<&str>,
    now: i64,
) -> AppResult<String> {
    let chat_id = match parent {
        Some(_) => format!("{SIDE_CHAT_ID_PREFIX}{}", Uuid::new_v4()),
        None => Uuid::new_v4().to_string(),
    };
    let title = placeholder_chat_title(&chat_id);
    let metadata = parent.map_or_else(
        || "{}".to_owned(),
        |parent| serde_json::json!({"ephemeral": true, "parentChatId": parent}).to_string(),
    );
    insert_chat_records(transaction, project_id, &chat_id, title, &metadata, now)?;
    for statement in [
        "UPDATE project_layouts SET active_tab_id=?2,updated_at=?3 WHERE project_id=?1",
        "UPDATE acp_project_usage SET chat_count=chat_count+1,revision=revision+1 WHERE project_id=?1 AND ?2 IS NOT NULL AND ?3 IS NOT NULL",
        "UPDATE acp_store_usage SET chat_count=chat_count+1,revision=revision+1 WHERE singleton=1 AND ?1 IS NOT NULL AND ?2 IS NOT NULL AND ?3 IS NOT NULL",
    ] {
        transaction
            .execute(statement, params![project_id, chat_id, now])
            .db()?;
    }
    Ok(chat_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_seed_primitives_populate_consistent_rows() {
        let database = crate::test_database::open_database(Path::new(":memory:")).unwrap();
        let root_dir = std::env::temp_dir().canonicalize().unwrap();
        let side_id = {
            let mut connection = database.write_connection().unwrap();
            let transaction = connection.transaction().unwrap();
            insert_project_row(&transaction, "proj-1", "Project One", 100).unwrap();
            insert_root(&transaction, "proj-1", "root-1", &root_dir, 0).unwrap();
            seed_empty_project(&transaction, "proj-1", Some("root-1"), 100).unwrap();
            assert_eq!(
                active_project_in(&transaction).unwrap().as_deref(),
                Some("proj-1")
            );
            let chat_id = seed_chat_in(&transaction, "proj-1", None, 200).unwrap();
            let side_id = seed_chat_in(&transaction, "proj-1", Some(&chat_id), 300).unwrap();
            transaction.commit().unwrap();
            side_id
        };

        assert!(side_id.starts_with(SIDE_CHAT_ID_PREFIX));
        let counts: (i64, i64, i64, i64) = database
            .connection()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM chats WHERE project_id='proj-1'),
                        (SELECT COUNT(*) FROM workbench_tabs WHERE project_id='proj-1'),
                        (SELECT COUNT(*) FROM chat_tabs WHERE project_id='proj-1'),
                        (SELECT chat_count FROM acp_project_usage WHERE project_id='proj-1')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(counts, (2, 2, 2, 2));
    }
}
