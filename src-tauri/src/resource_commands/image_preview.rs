use base64::Engine as _;
use std::io::Read as _;
use tauri::{AppHandle, Manager};

use crate::project_registry::ProjectRegistryStore;
use crate::state::AppState;
use sage_domain::resource::ResourceRef;

const MAX_IMAGE_PREVIEW_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePreviewFile {
    pub data_url: String,
    pub mime_type: &'static str,
    pub byte_len: u64,
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"\x00\x00\x01\x00") {
        Some("image/x-icon")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.get(4..12) == Some(b"ftypavif") || bytes.get(4..12) == Some(b"ftypavis") {
        Some("image/avif")
    } else {
        None
    }
}

#[tauri::command]
pub async fn read_workspace_image_preview(
    app: AppHandle,
    resource: ResourceRef,
) -> Result<ImagePreviewFile, String> {
    let database = app.state::<AppState>().database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let workspace = database.resolve_active_resource(&resource)?;
        let file = sage_workspace::open_workspace_text_file(
            workspace.root(),
            workspace.root_identity(),
            &resource.relative_path,
            None,
        )?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(sage_core::error::AppError::InvalidRequest(
                "resource is not a file".into(),
            ));
        }
        if metadata.len() > MAX_IMAGE_PREVIEW_BYTES {
            return Err(sage_core::error::AppError::ResourceLimit(
                "image exceeds the 10 MiB preview limit".into(),
            ));
        }
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_PREVIEW_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_IMAGE_PREVIEW_BYTES {
            return Err(sage_core::error::AppError::ResourceLimit(
                "image exceeds the 10 MiB preview limit".into(),
            ));
        }
        let mime_type = sniff_image_mime(&bytes).ok_or_else(|| {
            sage_core::error::AppError::InvalidRequest(
                "file is not a supported image format".into(),
            )
        })?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(ImagePreviewFile {
            data_url: format!("data:{mime_type};base64,{encoded}"),
            mime_type,
            byte_len: bytes.len() as u64,
        })
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}
