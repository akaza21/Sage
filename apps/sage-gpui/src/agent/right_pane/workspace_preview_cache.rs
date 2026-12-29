//! Bounded off-thread cache for the active `WorkspaceFile` preview + shared image bitmap copy.

use gpui::{AppContext as _, ClipboardItem, Context, Task};
use sage_core::artifacts::{
    ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactMediaManifest, ArtifactMediaSource, mime_for_media_ext,
};
use sage_domain::resource::ResourceRef;

use super::AgentRightPane;
use super::artifact_model::ArtifactOrigin;
use crate::mermaid::viewers::load_media_image_raw;
use crate::ui::{copy_and_toast, toast};

type PreviewKey = (String, String, u64);

#[derive(Default)]
pub(super) struct WorkspacePreviewCache {
    cached: Option<(PreviewKey, Result<String, String>)>,
    requested: Option<PreviewKey>,
    task: Option<Task<()>>,
}

impl WorkspacePreviewCache {
    pub(super) fn clear(&mut self) {
        (self.cached, self.requested, self.task) = (None, None, None);
    }

    pub(super) fn get(&self, res: &ResourceRef, rev: u64) -> Option<&Result<String, String>> {
        self.cached
            .as_ref()
            .filter(|((r, p, v), _)| *v == rev && r == &res.root_id && p == &res.relative_path)
            .map(|(_, entry)| entry)
    }
}

pub(super) fn workspace_media_manifest_json(res: &ResourceRef, lang: &str) -> Option<String> {
    let ext = res
        .relative_path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_else(|| lang.to_ascii_lowercase());
    let mime = mime_for_media_ext(&ext)?;
    ArtifactMediaManifest {
        sage_media: ARTIFACT_MEDIA_MANIFEST_VERSION,
        source: ArtifactMediaSource::Workspace,
        sha256: None,
        ext: Some(ext),
        root_id: Some(res.root_id.clone()),
        relative_path: Some(res.relative_path.clone()),
        mime: mime.to_owned(),
        bytes: 0,
        width: None,
        height: None,
        has_alpha: matches!(
            mime,
            "image/png" | "image/webp" | "image/gif" | "image/svg+xml"
        ),
    }
    .to_json_string()
    .ok()
}

impl AgentRightPane {
    pub(super) fn sync_workspace_preview_async(&mut self, cx: &mut Context<Self>) {
        let Some((_, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let ArtifactOrigin::WorkspaceFile { resource, .. } = &art.origin else {
            return;
        };
        if matches!(art.kind, "Image" | "Audio" | "Video") {
            return;
        }
        let (pid, rev, rt) = {
            let s = self.state.read(cx);
            let Some(pid) = s.active_project.as_ref().map(|p| p.id.clone()) else {
                return;
            };
            (pid, s.git_revision, s.runtime.clone())
        };
        let key = (
            resource.root_id.clone(),
            resource.relative_path.clone(),
            rev,
        );
        if self.workspace_previews.get(resource, rev).is_some()
            || self.workspace_previews.requested.as_ref() == Some(&key)
        {
            return;
        }
        self.workspace_previews.requested = Some(key.clone());
        let res = resource.clone();
        self.workspace_previews.task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let (bytes, _, is_text) = rt
                        .read_workspace_preview_all(&pid, &res)
                        .map_err(|e| e.public_message())?;
                    if !is_text {
                        return Err("Binary file cannot be rendered as text preview.".into());
                    }
                    String::from_utf8(bytes)
                        .map_err(|_| "Workspace file is not valid UTF-8 text.".into())
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.workspace_previews.task = None;
                if pane.workspace_previews.requested.as_ref() == Some(&key) {
                    pane.workspace_previews.requested = None;
                }
                pane.workspace_previews.cached = Some((key, loaded));
                cx.notify();
            });
        }));
    }

    pub(super) fn copy_image_artifact_bitmap(&self, content: String, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let (pid, rt) = {
            let s = state.read(cx);
            (
                s.active_project
                    .as_ref()
                    .map(|p| p.id.clone())
                    .unwrap_or_default(),
                s.runtime.clone(),
            )
        };
        cx.spawn(async move |_, cx| {
            let text = content.clone();
            let loaded = cx
                .background_spawn(async move { load_media_image_raw(&rt, &pid, &text).ok() })
                .await;
            let _ = cx.update(|cx| match loaded {
                Some((img, _, _)) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&img));
                    toast(&state, "Copied image to clipboard.", false, cx);
                }
                None => copy_and_toast(&state, content, "Copied artifact to clipboard.", cx),
            });
        })
        .detach();
    }
}
