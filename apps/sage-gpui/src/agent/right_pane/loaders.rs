//! Background async loaders for scoped diffs, file peeks, pinned apps, and Git status.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Stateful, Styled, div, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, v_flex};
use sage_domain::repository::FileChange;
use sage_git::diff::GitDiffScope;

use crate::editor::diff_model::PreparedDiff;
use crate::editor::image_tab::{decode_render_image, image_format_for_path};
use crate::mermaid::highlight::highlight_code_lines;
use crate::theme::SagePalette;

use super::changes::ChangeScope;
use super::file_peek::is_svg_path;
use super::{AgentRightPane, CacheKey, FilePeekContent, LoadedImagePeek, MAX_DIFF_LINES};

const MAX_INLINE_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;

pub(super) fn drop_cached_file_image(
    cache: Option<(CacheKey, Result<FilePeekContent, String>)>,
    cx: &mut App,
) {
    if let Some((_, Ok(FilePeekContent::Image { peek, .. }))) = cache {
        crate::editor::image_tab::drop_render_image(peek.image, cx);
    }
}

pub(super) fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/')
        .map_or((path, ""), |(dir, file)| (file, dir))
}

pub(super) fn icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    sz: f32,
    fg: Hsla,
    hover_bg: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |h| h.bg(hover_bg))
        .child(Icon::new(icon).size(px(sz)).text_color(fg))
}

pub(super) fn empty_state(icon: IconName, msg: &'static str, p: &SagePalette) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(20.0))
        .child(Icon::new(icon).size(px(20.0)).text_color(p.text_muted))
        .child(div().text_xs().text_color(p.text_muted).child(msg))
}

pub(super) fn notice_row(msg: &str, p: &SagePalette) -> AnyElement {
    div()
        .px(px(12.0))
        .py(px(14.0))
        .text_xs()
        .text_color(p.text_muted)
        .child(msg.to_owned())
        .into_any_element()
}

fn same_target_file(cached: &CacheKey, next: &CacheKey) -> bool {
    cached.0 == next.0 && cached.1 == next.1 && cached.2 == next.2 && cached.4 == next.4
}

fn scope_to_git(scope: ChangeScope) -> (Option<GitDiffScope>, u8) {
    match scope {
        ChangeScope::Staged => (Some(GitDiffScope::Staged), 1),
        ChangeScope::Unstaged => (Some(GitDiffScope::Unstaged), 2),
        ChangeScope::ThisTurn | ChangeScope::ThisChat => (None, 0),
    }
}

impl AgentRightPane {
    pub(super) fn clear_diff_cache(&mut self) {
        self.diff_cache = None;
        self.diff_prepared = None;
        self.diff_list_state.reset(0);
        self.diff_requested_key = None;
        self.diff_loading = false;
        self.diff_task = None;
    }

    pub(super) fn sync_diff_prepared(&mut self, split: bool) {
        let needs_rebuild = match (&self.diff_cache, &self.diff_prepared) {
            (Some((_, Ok(d))), _) if d.binary || d.hunks.is_empty() => {
                self.diff_prepared = None;
                self.diff_list_state.reset(0);
                false
            }
            (Some((_, Ok(_))), Some((prev_split, _))) => *prev_split != split,
            (Some((_, Ok(_))), None) => true,
            _ => {
                if self.diff_prepared.is_some() {
                    self.diff_prepared = None;
                    self.diff_list_state.reset(0);
                }
                false
            }
        };
        if needs_rebuild && let Some((_, Ok(diff))) = &self.diff_cache {
            let prep = PreparedDiff::build(diff, split, MAX_DIFF_LINES);
            let len = prep.virtual_len(self.comment_line);
            self.diff_prepared = Some((split, prep));
            self.diff_list_state.reset(len);
        }
    }

    pub(super) fn sync_diff_list_len(&mut self) {
        let len = self
            .diff_prepared
            .as_ref()
            .map_or(0, |(_, p)| p.virtual_len(self.comment_line));
        self.diff_list_state.reset(len);
    }

    pub(super) fn set_file_cache(
        &mut self,
        next: Option<(CacheKey, Result<FilePeekContent, String>)>,
        cx: &mut Context<Self>,
    ) {
        drop_cached_file_image(std::mem::replace(&mut self.file_cache, next), cx);
    }

    pub(super) fn sync_pinned_apps_async(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.clone(),
            )
        };
        if self.pinned_apps_project.as_ref() == Some(&pid) {
            return;
        }
        self.pinned_apps_project = Some(pid.clone());
        let expected_pid = pid.clone();
        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let apps = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(pid.as_deref()) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.pinned_apps_project.as_ref() == Some(&expected_pid) {
                    pane.pinned_apps_cache = apps;
                    pane.pinned_apps_task = None;
                    cx.notify();
                }
            });
        }));
    }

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
        let (git_scope, scope_tag) = scope_to_git(self.scope);
        let key: CacheKey = (
            pid.clone(),
            resource.root_id.clone(),
            resource.relative_path.clone(),
            revision,
            scope_tag,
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
            self.diff_prepared = None;
            self.diff_list_state.reset(0);
        }

        self.diff_requested_key = Some(key.clone());
        self.diff_loading = true;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .git_scoped_file_diff(&pid, &resource, git_scope)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.diff_requested_key.as_ref() == Some(&key) {
                    pane.diff_cache = Some((key, result));
                    pane.diff_prepared = None;
                    pane.diff_loading = false;
                    pane.diff_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn sync_active_file(&mut self, cx: &mut Context<Self>) {
        let (resource, pid, revision, runtime, is_dark) = {
            let s = self.state.read(cx);
            (
                s.right_pane_file.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.git_revision.wrapping_add(s.editor_save_revision),
                s.runtime.clone(),
                s.palette().is_dark,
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
            u8::from(is_dark),
        );
        if self.file_cache.as_ref().is_some_and(|(k, _)| k == &key)
            || self.file_requested_key.as_ref() == Some(&key)
        {
            return;
        }
        let target_changed = !self
            .file_cache
            .as_ref()
            .is_some_and(|(k, _)| k.0 == key.0 && k.1 == key.1 && k.2 == key.2);
        if target_changed {
            self.file_view_source = false;
            self.file_open_menu = false;
            self.set_file_cache(None, cx);
        }

        let image_format = image_format_for_path(&resource.relative_path);
        let svg_renderer = image_format.map(|_| cx.svg_renderer());
        let is_svg = is_svg_path(&resource.relative_path);
        let hl_theme = cx.theme().highlight_theme.clone();
        let ext = resource
            .relative_path
            .rsplit_once('.')
            .map(|(_, e)| e.to_owned())
            .unwrap_or_default();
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
                        let (svg_lines, svg_max_chars) = if is_svg && bytes.len() <= 256 * 1024 {
                            std::str::from_utf8(&bytes)
                                .ok()
                                .map(|src| {
                                    let (lines, mc, _) =
                                        highlight_code_lines(src, "html", hl_theme.as_ref());
                                    (Some(Arc::new(lines)), mc)
                                })
                                .unwrap_or((None, 0))
                        } else {
                            (None, 0)
                        };
                        let (image, byte_len, dimensions) =
                            decode_render_image(format, bytes, svg_renderer)?;
                        return Ok(FilePeekContent::Image {
                            peek: LoadedImagePeek {
                                image,
                                format,
                                byte_len,
                                dimensions,
                            },
                            svg_lines,
                            svg_max_chars,
                        });
                    }
                    let byte_len = runtime
                        .resolve_resource_path(&pid, &resource)
                        .map(|(_, len)| len)
                        .unwrap_or(0);
                    if byte_len > MAX_INLINE_PREVIEW_BYTES {
                        return Ok(FilePeekContent::Unpreviewable {
                            reason: "File is too large for inline preview.".into(),
                            byte_len,
                        });
                    }
                    match runtime.read_text_file(&pid, &resource) {
                        Ok(file) => {
                            let (lines, max_chars, _) =
                                highlight_code_lines(&file.content, &ext, hl_theme.as_ref());
                            Ok(FilePeekContent::Text {
                                raw: Arc::new(file.content),
                                lines: Arc::new(lines),
                                max_chars,
                            })
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            let lower = msg.to_ascii_lowercase();
                            let unpreviewable = ["binary", "utf-8", "utf8", "large", "limit"]
                                .iter()
                                .any(|kw| lower.contains(kw));
                            if unpreviewable {
                                Ok(FilePeekContent::Unpreviewable {
                                    reason: "Binary or unsupported file format.".into(),
                                    byte_len,
                                })
                            } else {
                                Err(msg)
                            }
                        }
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
