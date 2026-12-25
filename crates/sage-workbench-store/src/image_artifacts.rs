use std::path::Path;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;
use sage_images::attachment::ImageAttachedContext;

fn invalid(message: &str) -> AppError {
    AppError::InvalidRequest(message.into())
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
    let row: Option<(String, i64, i64, i64, String, String, String)> = connection.maybe(
        "SELECT mime_type,width,height,full_bytes,full_sha256,lifecycle,label
             FROM chat_image_artifacts WHERE id=?1 AND project_id=?2 AND chat_id=?3",
        params![image.artifact_id, project_id, chat_id],
        |row| row.try_into(),
    )?;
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
