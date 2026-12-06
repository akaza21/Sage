use std::{fs::File, io::Read};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::{IMAGE_LABEL_BYTES, IMAGE_UPLOAD_BYTES};
use sage_db::database::Database;
use sage_images::{attachment::ImageAttachedContext, remove_pending_image};
use serde::Serialize;

use sage_core::error::{AppError, AppResult};
use sage_images::{ingest_image, normalize_upload};

pub struct PickedImage {
    file: File,
    media_type: ImageMediaType,
    label: String,
}

impl PickedImage {
    pub(super) fn new(file: File, media_type: ImageMediaType, name: &str) -> Self {
        let mut end = name.len().min(IMAGE_LABEL_BYTES);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            file,
            media_type,
            label: name[..end].to_owned(),
        }
    }

    fn read(self) -> Result<PreparedImage, String> {
        let mut bytes = Vec::new();
        (&self.file)
            .take(IMAGE_UPLOAD_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read attachment.")?;
        if bytes.len() > IMAGE_UPLOAD_BYTES {
            return Err(super::limits::IMAGE_OVER.clone());
        }
        drop(self.file);
        prepare_image(self.media_type, bytes, self.label).map_err(|error| error.to_string())
    }
}

pub async fn prepare(images: Vec<PickedImage>) -> Result<Vec<PreparedImage>, String> {
    let mut prepared = Vec::with_capacity(images.len());
    for image in images {
        let permit = sage_images::image_work_permit().await;
        let image = sage_core::rt::spawn_blocking(move || image.read())
            .await
            .map_err(|_| "Attachment reader failed.")??;
        drop(permit);
        prepared.push(image);
    }
    Ok(prepared)
}

pub fn store(
    database: &Database,
    project: &str,
    chat: &str,
    images: &[PreparedImage],
) -> Result<Vec<ImageAttachedContext>, String> {
    let mut stored = Vec::with_capacity(images.len());
    for image in images {
        match store_image(database, project, chat, image) {
            Ok(context) => stored.push(context),
            Err(error) => {
                unstore(database, project, chat, &stored);
                return Err(error.to_string());
            }
        }
    }
    Ok(stored)
}

pub fn unstore(database: &Database, project: &str, chat: &str, images: &[ImageAttachedContext]) {
    let Ok(connection) = database.write_connection() else {
        return;
    };
    let Ok(root) = database.image_artifact_root() else {
        return;
    };
    for image in images {
        let _ = remove_pending_image(&connection, root, project, chat, &image.artifact_id);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftImage {
    media_type: ImageMediaType,
    label: String,
    data_base64: String,
}

pub fn for_draft(images: Vec<PreparedImage>) -> Vec<DraftImage> {
    images
        .into_iter()
        .map(|image| DraftImage {
            media_type: image.media_type,
            data_base64: STANDARD.encode(&image.bytes),
            label: image.label,
        })
        .collect()
}

pub struct PreparedImage {
    pub media_type: ImageMediaType,
    pub bytes: Vec<u8>,
    pub label: String,
}

pub fn prepare_image(
    media_type: ImageMediaType,
    bytes: Vec<u8>,
    label: String,
) -> AppResult<PreparedImage> {
    if bytes.is_empty() || bytes.len() > IMAGE_UPLOAD_BYTES {
        return Err(AppError::ResourceLimit(
            "image upload exceeds its bound".into(),
        ));
    }
    let (media_type, bytes) = match normalize_upload(media_type, &bytes)? {
        Some(normalized) => {
            drop(bytes);
            (normalized.media_type, normalized.bytes)
        }
        None => (media_type, bytes),
    };
    Ok(PreparedImage {
        media_type,
        bytes,
        label,
    })
}

pub fn store_image(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    image: &PreparedImage,
) -> AppResult<ImageAttachedContext> {
    if crate::service::project_roots::active_project_id(&database.read_connection())?.as_deref()
        != Some(project_id)
    {
        return Err(AppError::InvalidRequest(
            "image project is not active".into(),
        ));
    }
    let connection = database.write_connection()?;
    ingest_image(
        &connection,
        database.image_artifact_root()?,
        project_id,
        chat_id,
        image.media_type,
        &image.bytes,
        &image.label,
    )
}
