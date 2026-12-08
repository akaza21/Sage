use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::error::{AppError, AppResult};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_images::attachment::ImageAttachedContext;

#[cfg(any(test, feature = "test-support"))]
mod test_support;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{ingest_test_image, insert_test_image};

fn invalid(message: &str) -> AppError {
    AppError::InvalidRequest(message.into())
}

pub fn ingest_image(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    media_type: ImageMediaType,
    bytes: &[u8],
    label: &str,
) -> AppResult<ImageAttachedContext> {
    let connection = database.write_connection()?;
    let written =
        sage_images::write_image_files(database.image_artifact_root()?, media_type, bytes, label)?;
    let image = &written.context;
    let inserted = connection
        .execute(
            "INSERT INTO chat_image_artifacts(
             id,project_id,chat_id,queue_id,session_id,turn_id,lifecycle,mime_type,
             width,height,full_bytes,full_sha256,thumbnail_bytes,thumbnail_sha256,
             label,created_at,updated_at
             ) VALUES (?1,?2,?3,NULL,NULL,NULL,'pending',?4,?5,?6,?7,?8,?9,?10,?11,unixepoch(),unixepoch())",
            params![
                image.artifact_id,
                project_id,
                chat_id,
                image.media_type.as_str(),
                image.width,
                image.height,
                i64::from(image.byte_length),
                image.sha256,
                written.thumbnail_bytes,
                written.thumbnail_sha256,
                image.label
            ],
        )
        .db();
    match inserted {
        Ok(_) => Ok(written.context),
        Err(error) => {
            written.discard();
            Err(error)
        }
    }
}

pub fn remove_pending_image(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
) -> AppResult<()> {
    let root = database.image_artifact_root()?;
    sage_images::canonical_artifact_id(artifact_id, true)?;
    sage_images::validate_root(root)?;
    let removed = database
        .write_connection()?
        .execute(
            "DELETE FROM chat_image_artifacts
         WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND lifecycle='pending'",
            params![artifact_id, project_id, chat_id],
        )
        .db()?;
    if removed != 1 {
        return Err(invalid("pending image artifact is unavailable"));
    }
    sage_images::remove_artifact_files(root, artifact_id)
}

pub fn read_image_thumbnail(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
) -> AppResult<Vec<u8>> {
    let root = database.image_artifact_root()?;
    sage_images::canonical_artifact_id(artifact_id, false)?;
    sage_images::validate_root(root)?;
    let row: Option<(i64, String)> = database
        .connection()
        .query_row(
            "SELECT thumbnail_bytes,thumbnail_sha256 FROM chat_image_artifacts
             WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND lifecycle='pending'",
            params![artifact_id, project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?;
    let Some((length, hash)) = row else {
        return Err(invalid("image artifact is unavailable"));
    };
    sage_images::read_thumbnail_file(root, artifact_id, length, &hash)
}

pub fn verify_image_reference(
    connection: &Connection,
    root: &Path,
    project_id: &str,
    chat_id: &str,
    image: &ImageAttachedContext,
) -> AppResult<Vec<u8>> {
    sage_images::canonical_artifact_id(&image.artifact_id, false)?;
    sage_images::validate_root(root)?;
    let row: Option<(String, i64, i64, i64, String, String, String)> = connection
        .query_row(
            "SELECT mime_type,width,height,full_bytes,full_sha256,lifecycle,label
             FROM chat_image_artifacts WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![image.artifact_id, project_id, chat_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .db()?;
    let Some((mime, width, height, length, hash, state, label)) = row else {
        return Err(invalid("image artifact is unavailable"));
    };
    let expected_mime = sage_images::expected_mime(image.media_type)?;
    if mime != expected_mime
        || width != i64::from(image.width)
        || height != i64::from(image.height)
        || length != i64::from(image.byte_length)
        || hash != image.sha256
        || label != image.label
        || !matches!(state.as_str(), "pending" | "queued" | "inFlight")
    {
        return Err(invalid(
            "image artifact reference does not match its owner-bound record",
        ));
    }
    sage_images::read_full_file(root, &image.artifact_id, length, &hash)
}

pub fn verify_image_references(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    images: &[&ImageAttachedContext],
) -> AppResult<Vec<(ImageMediaType, Vec<u8>)>> {
    let root = database.image_artifact_root()?;
    let connection = database.connection();
    images
        .iter()
        .map(|image| {
            verify_image_reference(&connection, root, project_id, chat_id, image)
                .map(|bytes| (image.media_type, bytes))
        })
        .collect()
}

pub fn retire_sent_images(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    artifact_ids: &[&str],
) -> AppResult<()> {
    let root = database.image_artifact_root()?;
    let connection = database.connection();
    sage_images::validate_root(root)?;
    for id in artifact_ids {
        let retired = connection
            .execute(
                "UPDATE chat_image_artifacts SET lifecycle='retired',updated_at=?4
             WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND lifecycle='pending'",
                params![id, project_id, chat_id, sage_core::time::now_millis()],
            )
            .db()?;
        if retired == 1 {
            let _ = sage_images::remove_image_file(&sage_images::full_path(root, id));
        }
    }
    Ok(())
}

pub fn reconcile_image_artifacts(database: &Database, root: &Path) -> AppResult<usize> {
    let connection = database.connection();
    sage_images::validate_root(root)?;
    connection
        .execute(
            "DELETE FROM chat_image_artifacts WHERE lifecycle='pending'",
            [],
        )
        .db()?;
    let mut statement = connection
        .prepare(
            "SELECT id,lifecycle,full_bytes,full_sha256,thumbnail_bytes,thumbnail_sha256
         FROM chat_image_artifacts ORDER BY id",
        )
        .db()?;
    let mut rows = statement.query([]).db()?;
    let mut damaged = 0;
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let lifecycle: String = row.get(1).db()?;
        let full_bytes: i64 = row.get(2).db()?;
        let full_sha256: String = row.get(3).db()?;
        let thumbnail_bytes: i64 = row.get(4).db()?;
        let thumbnail_sha256: String = row.get(5).db()?;
        if !sage_images::artifact_files_intact(
            root,
            &id,
            lifecycle == "retired",
            (full_bytes, &full_sha256),
            (thumbnail_bytes, &thumbnail_sha256),
        ) {
            damaged += 1;
        }
    }
    drop(rows);
    drop(statement);
    sage_images::sweep_artifact_directory(root, |id| {
        connection
            .query_row(
                "SELECT lifecycle FROM chat_image_artifacts WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .db()
    })?;
    Ok(damaged)
}
