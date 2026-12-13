//! Background async loaders for diffs, file peeks, and workspace Git status.
//!
//! Ensures zero Git CLI or disk I/O runs synchronously on the GPUI render thread.

use gpui::Context;
use sage_domain::repository::FileChange;

use crate::editor::image_tab::{decode_render_image, image_format_for_path};

use super::{AgentRightPane, CacheKey, FilePeekContent, LoadedImagePeek};

fn same_target_file(cached: &CacheKey, next: &CacheKey) -> bool {
    cached.0 == next.0 && cached.1 == next.1 && cached.2 == next.2
}

impl AgentRightPane {
    pub(super) fn sync_active_diff(&mut self, changes: &[FileChange], cx: &mut Context<Self>) {
        if changes.is_empty() {
            self.selected_change_idx = 0;
            self.last_change_count = 0;
            self.clear_diff_cache();
            return;
        }

        let (follow_latest, pid, revision, runtime) = {
            let s = self.state.read(cx);
            (
                s.right_pane_follow_latest,
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.git_revision,
                s.runtime.clone(),
            )
        };
        if follow_latest && changes.len() > self.last_change_count {
            self.selected_change_idx = changes.len() - 1;
        }
        self.last_change_count = changes.len();
        self.selected_change_idx = self.selected_change_idx.min(changes.len() - 1);

        let Some(pid) = pid else {
            self.clear_diff_cache();
            return;
        };
        let resource = changes[self.selected_change_idx].resource.clone();
        let key: CacheKey = (
            pid.clone(),
            resource.root_id.clone(),
            resource.relative_path.clone(),
            revision,
        );
        if self.diff_cache.as_ref().is_some_and(|(k, _)| k == &key)
            || self.diff_requested_key.as_ref() == Some(&key)
        {
            return;
        }
        if !self
            .diff_cache
            .as_ref()
            .is_some_and(|(k, _)| same_target_file(k, &key))
        {
            self.diff_cache = None;
        }

        self.diff_requested_key = Some(key.clone());
        self.diff_loading = true;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .git_file_diff(&pid, &resource)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.diff_requested_key.as_ref() == Some(&key) {
                    pane.diff_cache = Some((key, result));
                    pane.diff_loading = false;
                    pane.diff_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn sync_active_file(&mut self, cx: &mut Context<Self>) {
        let (resource, pid, revision, runtime) = {
            let s = self.state.read(cx);
            (
                s.right_pane_file.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.git_revision.wrapping_add(s.editor_save_revision),
                s.runtime.clone(),
            )
        };
        let (Some(resource), Some(pid)) = (resource, pid) else {
            self.set_file_cache(None, cx);
            self.file_requested_key = None;
            self.file_loading = false;
            self.file_task = None;
            return;
        };

        let key: CacheKey = (
            pid.clone(),
            resource.root_id.clone(),
            resource.relative_path.clone(),
            revision,
        );
        if self.file_cache.as_ref().is_some_and(|(k, _)| k == &key)
            || self.file_requested_key.as_ref() == Some(&key)
        {
            return;
        }
        if !self
            .file_cache
            .as_ref()
            .is_some_and(|(k, _)| same_target_file(k, &key))
        {
            self.set_file_cache(None, cx);
        }

        let image_format = image_format_for_path(&resource.relative_path);
        let svg_renderer = image_format.map(|_| cx.svg_renderer());
        self.file_requested_key = Some(key.clone());
        self.file_loading = true;
        self.file_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let (Some(format), Some(svg_renderer)) = (image_format, svg_renderer) {
                        let bytes = runtime
                            .read_image_file(&pid, &resource)
                            .map_err(|err| err.to_string())?;
                        let (image, byte_len, dimensions) =
                            decode_render_image(format, bytes, svg_renderer)?;
                        Ok(FilePeekContent::Image(LoadedImagePeek {
                            image,
                            format,
                            byte_len,
                            dimensions,
                        }))
                    } else {
                        runtime
                            .read_text_file(&pid, &resource)
                            .map(|file| FilePeekContent::Text(file.content))
                            .map_err(|err| err.to_string())
                    }
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.file_requested_key.as_ref() == Some(&key) {
                    pane.set_file_cache(Some((key, result)), cx);
                    pane.file_loading = false;
                    pane.file_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.clear_diff_cache();
        self.open_popover = None;
        let (pid, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.clone(),
            )
        };
        let Some(pid) = pid else {
            cx.notify();
            return;
        };
        let expected_pid = pid.clone();
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.git_status(&pid) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.git_task = None;
                pane.state.update(cx, |s, cx| {
                    let same_project = s
                        .active_project
                        .as_ref()
                        .is_some_and(|p| p.id == expected_pid);
                    if !same_project {
                        return;
                    }
                    match result {
                        Ok(status) => {
                            s.repositories = status;
                            s.git_revision = s.git_revision.wrapping_add(1);
                            s.projection_revision = s.projection_revision.wrapping_add(1);
                        }
                        Err(err) => {
                            s.push_toast(format!("Git refresh failed: {err}"), true);
                        }
                    }
                    cx.notify();
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}
