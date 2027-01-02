//! Bounded off-thread cancellable cache for the active `WorkspaceFile` preview + bitmap copy (`#1419`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Task, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use sage_core::artifacts::{
    ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactMediaManifest, ArtifactMediaSource, mime_for_media_ext,
};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;

use super::artifact_model::{ArtifactOrigin, is_media, workspace_file_has_preview};
use super::artifacts::ChatArtifact;
use super::{AgentRightPane, empty_state};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{copy_and_toast, outlined_button, toast, words};
use sage_gpui_diagrams::mermaid::viewers::load_media_image_raw;

type PreviewKey = (HostId, String, String, u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WorkspacePreviewStatus {
    Loading,
    Ready,
    Failed(String),
}

#[derive(Default)]
pub(super) struct WorkspacePreviewCache {
    cached: Option<(PreviewKey, Result<String, String>)>,
    requested: Option<PreviewKey>,
    cancel: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl Drop for WorkspacePreviewCache {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl WorkspacePreviewCache {
    pub(super) fn clear(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        (self.cached, self.requested, self.task) = (None, None, None);
    }

    pub(super) fn get(
        &self,
        host: HostId,
        res: &ResourceRef,
        rev: u64,
    ) -> Option<&Result<String, String>> {
        self.cached
            .as_ref()
            .filter(|((h, r, p, v), _)| {
                *h == host && *v == rev && r == &res.root_id && p == &res.relative_path
            })
            .map(|(_, entry)| entry)
    }

    pub(super) fn status(
        &self,
        host: HostId,
        res: &ResourceRef,
        rev: u64,
    ) -> WorkspacePreviewStatus {
        match self.get(host, res, rev) {
            Some(Ok(_)) => WorkspacePreviewStatus::Ready,
            Some(Err(err)) => WorkspacePreviewStatus::Failed(err.clone()),
            None => WorkspacePreviewStatus::Loading,
        }
    }
}

pub(super) fn render_workspace_preview_fallback(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<AnyElement> {
    let ArtifactOrigin::WorkspaceFile { resource, .. } = &sel.origin else {
        return None;
    };
    if is_media(sel.kind) || !workspace_file_has_preview(sel.kind) {
        return None;
    }
    let (host, rev) = {
        let s = pane.state.read(cx);
        (s.active_host_id(), s.git_revision)
    };
    match pane.workspace_previews.status(host, resource, rev) {
        WorkspacePreviewStatus::Ready => None,
        WorkspacePreviewStatus::Loading => Some(
            v_flex()
                .w_full()
                .py(px(28.0))
                .items_center()
                .child(loading_line(
                    "rp-ws-preview-loading",
                    "Loading file preview…",
                    p,
                ))
                .into_any_element(),
        ),
        WorkspacePreviewStatus::Failed(err) => {
            let res = resource.clone();
            let retry = outlined_button("rp-ws-preview-retry", "Try again", p).on_click(
                cx.listener(|pane, _, _, cx| {
                    pane.workspace_previews.clear();
                    pane.sync_workspace_preview_async(cx);
                    cx.notify();
                }),
            );
            let open = outlined_button("rp-ws-preview-open-editor", "Open in Editor", p).on_click(
                cx.listener(move |pane, _, _, cx| {
                    pane.state
                        .update(cx, |s, cx| s.open_file_in_editor(res.clone(), cx));
                }),
            );
            Some(
                empty_state(IconName::File, "Preview unavailable.", p)
                    .child(words(11.5, p.text_muted, err))
                    .child(h_flex().gap(px(8.0)).child(retry).child(open))
                    .into_any_element(),
            )
        }
    }
}

pub(crate) fn workspace_media_manifest_json(res: &ResourceRef, lang: &str) -> Option<String> {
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
        if is_media(art.kind) || !workspace_file_has_preview(art.kind) {
            return;
        }
        let (host, pid, rev, rt) = {
            let s = self.state.read(cx);
            let Some(pid) = s.active_project.as_ref().map(|p| p.id.clone()) else {
                return;
            };
            (s.active_host_id(), pid, s.git_revision, s.runtime.clone())
        };
        let key = (
            host,
            resource.root_id.clone(),
            resource.relative_path.clone(),
            rev,
        );
        if self.workspace_previews.get(host, resource, rev).is_some()
            || self.workspace_previews.requested.as_ref() == Some(&key)
        {
            return;
        }
        if let Some(prev) = self.workspace_previews.cancel.take() {
            prev.store(true, Ordering::Release);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.workspace_previews.cancel = Some(Arc::clone(&cancel));
        self.workspace_previews.requested = Some(key.clone());
        let res = resource.clone();
        self.workspace_previews.task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let (bytes, _, is_text, _) = rt
                        .read_workspace_preview_all_cancellable(&pid, &res, &cancel)
                        .map_err(|e| e.public_message())?;
                    if !is_text {
                        return Err("Binary file cannot be rendered as text preview.".into());
                    }
                    String::from_utf8(bytes)
                        .map_err(|_| "Workspace file is not valid UTF-8 text.".into())
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.workspace_previews.requested.as_ref() != Some(&key) {
                    return;
                }
                pane.workspace_previews.task = None;
                pane.workspace_previews.cancel = None;
                pane.workspace_previews.requested = None;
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
            cx.update(|cx| match loaded {
                Some((img, _, _)) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&img));
                    toast(&state, "Copied image to clipboard", false, cx);
                }
                None => copy_and_toast(&state, content, "Copied image reference", cx),
            });
        })
        .detach();
    }
}
