//! Async document persistence (`open_editor_document`, `save_editor_document`,
//! `discard_editor_document`) and background Git gutter diff lookup for `CodeTabView`.

use gpui::{Context, Entity, Window};
use gpui_component::input::{EditorState, Position};
use sage_domain::editor::EditorDocument;

use crate::state::EditorTabKind;

use super::code_tab::CodeTabView;
use super::code_tab_bar::{compute_gutter_decorations, file_basename};

const CONFLICT_OPEN_MSG: &str =
    "File changed on disk while local edits were buffered. Save or Reload from disk.";
const CONFLICT_SAVE_MSG: &str =
    "File changed on disk since opened. Click Reload to discard local edits.";

impl CodeTabView {
    pub(super) fn spawn_load_document(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.loading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<(EditorDocument, String), String> = cx
                .background_executor()
                .spawn(async move {
                    let doc = runtime
                        .open_editor_document(&pid, &resource)
                        .map_err(|e| e.to_string())?;
                    let baseline = if doc.dirty {
                        runtime
                            .read_text_file(&pid, &resource)
                            .map(|f| f.content)
                            .unwrap_or_default()
                    } else {
                        doc.buffer.content.clone()
                    };
                    Ok((doc, baseline))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                view.load_task = None;
                match result {
                    Ok((doc, baseline)) => {
                        view.conflict_message = doc.conflict.map(|_| CONFLICT_OPEN_MSG.to_owned());
                        view.saved_content = baseline;
                        view.doc_base = Some(doc.base);
                        view.doc_line_ending = doc.line_ending;
                        view.doc_revision = doc.buffer.revision;
                        view.dirty = doc.dirty;
                        view.load_error = None;
                        view.pending_editor_content = Some(doc.buffer.content);
                        view.sync_tab_dirty(doc.dirty, cx);
                    }
                    Err(err) => {
                        view.load_error = Some(err);
                        view.pending_jump_line = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_git_gutter(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.gutter_task = Some(cx.spawn(async move |this, cx| {
            let diff = cx
                .background_executor()
                .spawn(async move { runtime.git_file_diff(&pid, &resource).ok() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.gutter_task = None;
                view.last_diff = diff;
                view.apply_gutter_decorations(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn apply_gutter_decorations(&self, cx: &mut Context<Self>) {
        let Some(diff) = &self.last_diff else {
            self.gutter_decorations.set(Vec::new(), cx);
            return;
        };
        let palette = self.state.read(cx).palette();
        let content = self.editor.read(cx).value();
        let decs = compute_gutter_decorations(&content, diff, palette);
        self.gutter_decorations.set(decs, cx);
    }

    pub(super) fn sync_tab_dirty(&self, dirty: bool, cx: &mut Context<Self>) {
        let tab_id = self.tab_id.clone();
        self.state.update(cx, |st, cx| {
            if let Some(tab) = st.editor_tabs.iter_mut().find(|t| t.id == tab_id)
                && let EditorTabKind::File {
                    dirty: tab_dirty, ..
                } = &mut tab.kind
            {
                *tab_dirty = dirty;
                cx.notify();
            }
        });
    }

    pub(super) fn save(&mut self, close_after: bool, cx: &mut Context<Self>) {
        if self.load_error.is_some() || self.saving {
            return;
        }
        let Some(base) = self.doc_base.clone() else {
            return;
        };
        let (pid, runtime) = self.project_and_runtime(cx);
        let expected_pid = pid.clone();
        let content = self.editor.read(cx).value().to_string();
        let line_ending = self.doc_line_ending.clone();
        let next_revision = self.doc_revision + 1;
        let resource = self.resource.clone();
        self.saving = true;
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let saved = runtime
                        .save_editor_document(
                            &pid,
                            &resource,
                            base,
                            line_ending,
                            next_revision,
                            content,
                        )
                        .map_err(|e| e.to_string())?;
                    let status = (saved.outcome != "conflict")
                        .then(|| runtime.git_status(&pid).ok())
                        .flatten();
                    Ok::<_, String>((saved, status))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                view.save_task = None;
                match outcome {
                    Ok((saved, _)) if saved.outcome == "conflict" => {
                        view.conflict_message = Some(CONFLICT_SAVE_MSG.into());
                        view.state.update(cx, |st, cx| {
                            st.push_toast("Save conflict: file modified externally on disk.", true);
                            cx.notify();
                        });
                    }
                    Ok((saved, status)) => {
                        view.saved_content = saved.document.buffer.content;
                        view.doc_base = Some(saved.document.base);
                        view.doc_line_ending = saved.document.line_ending;
                        view.doc_revision = saved.document.buffer.revision;
                        view.conflict_message = None;
                        view.dirty = false;
                        view.sync_tab_dirty(false, cx);
                        let name = file_basename(&view.resource.relative_path).to_owned();
                        let tab_id = view.tab_id.clone();
                        view.state.update(cx, |st, cx| {
                            if let Some(repo) = status
                                && st
                                    .active_project
                                    .as_ref()
                                    .is_some_and(|p| p.id == expected_pid)
                            {
                                st.repositories = repo;
                                st.git_revision = st.git_revision.wrapping_add(1);
                            }
                            st.editor_save_revision = st.editor_save_revision.wrapping_add(1);
                            st.push_toast(format!("Saved {name}"), false);
                            if close_after {
                                st.close_editor_tab(&tab_id, cx);
                            } else {
                                cx.notify();
                            }
                        });
                        if !close_after {
                            view.refresh_git_gutter(cx);
                        }
                    }
                    Err(err) => view.state.update(cx, |st, cx| {
                        st.push_toast(format!("Save failed: {err}"), true);
                        cx.notify();
                    }),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn reload_from_disk(&mut self, close_after: bool, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .discard_editor_document(&pid, &resource)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.load_task = None;
                match result {
                    Ok(doc) => {
                        view.saved_content = doc.buffer.content.clone();
                        view.doc_base = Some(doc.base);
                        view.doc_line_ending = doc.line_ending;
                        view.doc_revision = doc.buffer.revision;
                        view.conflict_message = None;
                        view.dirty = false;
                        view.sync_tab_dirty(false, cx);
                        if !close_after {
                            view.pending_editor_content = Some(doc.buffer.content);
                            view.refresh_git_gutter(cx);
                        }
                    }
                    Err(err) => view.state.update(cx, |st, cx| {
                        st.push_toast(format!("Discard failed: {err}"), true);
                        cx.notify();
                    }),
                }
                if close_after {
                    let tab_id = view.tab_id.clone();
                    view.state
                        .update(cx, |st, cx| st.close_editor_tab(&tab_id, cx));
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.pending_editor_content.is_some() {
            self.pending_jump_line = Some(line);
            cx.notify();
            return;
        }
        self.apply_jump_to_line(line, window, cx);
    }

    pub(super) fn apply_jump_to_line(
        &mut self,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = Position::new(line.saturating_sub(1) as u32, 0);
        self.editor.update(cx, |ed, cx| {
            ed.set_cursor_position(pos, window, cx);
        });
        let next = (line.max(1), 1);
        self.last_cursor = next;
        let tab_id = self.tab_id.clone();
        self.state.update(cx, |st, cx| {
            if st.active_editor_tab_id.as_deref() == Some(tab_id.as_str()) {
                st.active_file_line_col = next;
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn sync_cursor_position(
        &mut self,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let pos = editor.read(cx).cursor_position();
        let next = (pos.line as usize + 1, pos.character as usize + 1);
        if next == self.last_cursor {
            return;
        }
        self.last_cursor = next;
        let tab_id = self.tab_id.clone();
        self.state.update(cx, |st, cx| {
            if st.active_editor_tab_id.as_deref() == Some(tab_id.as_str()) {
                st.active_file_line_col = next;
                cx.notify();
            }
        });
    }

    fn project_and_runtime(&self, cx: &Context<Self>) -> (String, crate::runtime::BackendRuntime) {
        (self.project_id.clone(), self.state.read(cx).runtime.clone())
    }
}
