use std::collections::{HashMap, HashSet};

use crate::image_artifacts::verify_image_reference;
use rusqlite::{OptionalExtension, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_images::attachment::ImageAttachedContext;

pub fn replace_chat_queued_prompts_store(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    prompts_json: Option<&str>,
    images: &HashMap<String, (&str, &ImageAttachedContext)>,
    validate_against_stored: impl FnOnce(&HashMap<String, serde_json::Value>) -> AppResult<()>,
) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let belongs: Option<i64> = transaction
        .query_row(
            "SELECT 1 FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    if belongs.is_none() {
        return Err(AppError::InvalidRequest(
            "Queued Chat owner is absent".into(),
        ));
    }
    let stored = stored_prompts(&transaction, project_id, chat_id)?;
    validate_against_stored(&stored)?;
    if !images.is_empty() {
        let root = database.image_artifact_root()?;
        for (id, (_, image)) in images {
            verify_image_reference(&transaction, root, project_id, chat_id, image)?;
            let state: String = transaction
                .query_row(
                    "SELECT lifecycle FROM chat_image_artifacts WHERE id=?1",
                    [id],
                    |row| row.get(0),
                )
                .db()?;
            if !matches!(state.as_str(), "pending" | "queued") {
                return Err(AppError::InvalidRequest(
                    "Image artifact cannot enter a queued prompt".into(),
                ));
            }
        }
    }
    let mut queued_statement = transaction
        .prepare(
            "SELECT id FROM chat_image_artifacts WHERE project_id=?1 AND chat_id=?2 AND lifecycle='queued' ORDER BY id",
        )
        .db()?;
    let queued_rows = queued_statement
        .query_map(params![project_id, chat_id], |row| row.get::<_, String>(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    drop(queued_statement);
    let mut retired = Vec::new();
    for id in queued_rows {
        if !images.contains_key(&id) {
            transaction
                .execute(
                    "UPDATE chat_image_artifacts SET lifecycle='retired',queue_id=NULL,updated_at=?2 WHERE id=?1",
                    params![id, now_millis()],
                )
                .db()?;
            retired.push(id);
        }
    }
    for (id, (queue_id, _)) in images {
        transaction
            .execute(
                "UPDATE chat_image_artifacts SET lifecycle='queued',queue_id=?2,updated_at=?3 WHERE id=?1",
                params![id, queue_id, now_millis()],
            )
            .db()?;
    }
    if let Some(json) = prompts_json {
        transaction
            .execute(
                "INSERT INTO chat_queued_prompts(project_id, chat_id, prompts_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(chat_id) DO UPDATE SET
                   prompts_json=excluded.prompts_json,
                   updated_at=excluded.updated_at",
                params![project_id, chat_id, json, now_millis()],
            )
            .db()?;
    } else {
        transaction
            .execute(
                "DELETE FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2",
                params![project_id, chat_id],
            )
            .db()?;
    }
    transaction.commit().db()?;
    if !retired.is_empty() {
        let root = database.image_artifact_root()?;
        for id in retired {
            let _ = sage_images::remove_image_file(&root.join(format!("{id}.full")));
        }
    }
    Ok(())
}

pub fn load_project_queued_prompts_store<T>(
    database: &Database,
    project_id: &str,
    mut decode_and_verify: impl FnMut(
        &rusqlite::Connection,
        &str,
        &str,
        &mut HashSet<String>,
    ) -> AppResult<T>,
) -> AppResult<HashMap<String, T>> {
    let connection = database.connection();
    let mut statement = connection
        .prepare(
            "SELECT chat_id, prompts_json FROM chat_queued_prompts
             WHERE project_id=?1 ORDER BY chat_id LIMIT 129",
        )
        .db()?;
    let mut rows = statement.query([project_id]).db()?;
    let mut result = HashMap::new();
    let mut expected_images = HashSet::new();
    while let Some(row) = rows.next().db()? {
        if result.len() >= 128 {
            return Err(AppError::ResourceLimit("Too many Chat queues".into()));
        }
        let chat_id: String = row.get(0).db()?;
        let json: String = row.get(1).db()?;
        let decoded = decode_and_verify(&connection, &chat_id, &json, &mut expected_images)?;
        result.insert(chat_id, decoded);
    }
    drop(rows);
    drop(statement);
    let mut queued_statement = connection
        .prepare(
            "SELECT id FROM chat_image_artifacts WHERE project_id=?1 AND lifecycle='queued' ORDER BY id",
        )
        .db()?;
    let queued_rows = queued_statement
        .query_map([project_id], |row| row.get::<_, String>(0))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if queued_rows.len() != expected_images.len()
        || queued_rows.iter().any(|id| !expected_images.contains(id))
    {
        return Err(AppError::InvalidRequest(
            "Queued image artifacts disagree with durable Chat prompts".into(),
        ));
    }
    Ok(result)
}

pub fn verify_queued_image_identity(
    connection: &rusqlite::Connection,
    artifact_id: &str,
    prompt_id: &str,
) -> AppResult<()> {
    let identity: (String, String) = connection
        .query_row(
            "SELECT lifecycle,queue_id FROM chat_image_artifacts WHERE id=?1",
            [artifact_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .db()?;
    if identity.0 != "queued" || identity.1 != prompt_id {
        return Err(AppError::InvalidRequest(
            "Queued image artifact has a mismatched queue identity".into(),
        ));
    }
    Ok(())
}

fn stored_prompts(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> AppResult<HashMap<String, serde_json::Value>> {
    let json: Option<String> = transaction
        .query_row(
            "SELECT prompts_json FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    let prompts = json
        .and_then(|json| serde_json::from_str::<Vec<serde_json::Value>>(&json).ok())
        .unwrap_or_default();
    Ok(prompts
        .into_iter()
        .filter_map(|prompt| Some((prompt.get("id")?.as_str()?.to_owned(), prompt)))
        .collect())
}
