use gpui::{AppContext as _, AsyncApp, Context, WeakEntity};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::BufferRebaseRequest;
use sage_domain::resource::ResourceRef;

use super::code_document::{CodeDocument, DocumentEvent, MovedFile, SaveReason};
use super::code_tab_bar::file_basename;
use sage_gpui_core::native_dialog::{
    ALL_FILES_SAVE_FILTER, extract_win32_hwnd, prompt_save_path_with_filter,
};
use sage_gpui_core::state::editor_tab_id;
use sage_gpui_core::ui::toast;

impl CodeDocument {
    pub(super) fn save_as(&mut self, reason: SaveReason, cx: &mut Context<Self>) {
        if self.save_as_task.is_some() || self.loading || self.load_error.is_some() {
            return;
        }
        self.save_as_task = Some(cx.spawn(async move |this, cx| {
            let picked = Self::pick_new_file(&this, cx).await;
            while let Ok(Some(running)) = this.update(cx, |document, _| document.save_task.take()) {
                running.await;
            }
            let _ = this.update(cx, |document, cx| {
                document.save_as_task = None;
                match picked {
                    Ok(Some(file)) => document.save_in(file, reason, cx),
                    Ok(None) => {}
                    Err(err) => toast(
                        &document.state,
                        format!("Could not save: {}", err.public_message()),
                        true,
                        cx,
                    ),
                }
            });
        }));
    }

    async fn pick_new_file(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
    ) -> AppResult<Option<ResourceRef>> {
        let Ok((file, (project_id, runtime))) = this.update(cx, |document, cx| {
            (document.resource.clone(), document.project_and_runtime(cx))
        }) else {
            return Ok(None);
        };
        if runtime.host_for_project(&project_id).is_remote() {
            return Err(AppError::InvalidRequest(
                "a file on another host can't get a new name here yet. Create the file in \
                 Explorer, then paste the text into it."
                    .into(),
            ));
        }
        let window = cx.update(|cx| cx.active_window());
        let owner = window.and_then(|window| {
            let owner = window.update(cx, |_, window, _| extract_win32_hwnd(window));
            owner.ok().flatten()
        });
        let place = cx.background_spawn({
            let (project_id, runtime) = (project_id.clone(), runtime.clone());
            async move {
                runtime
                    .project_root_path(&project_id, &file.root_id)
                    .map(|root| (root, file))
            }
        });
        let Some((root, file)) = place.await else {
            return Ok(None);
        };
        let path = file.shown_path();
        let mut name = file_basename(path).to_owned();
        if file.is_untitled() {
            name.push_str(".txt");
        }
        let folder = root.join(path).parent().map_or(root, Into::into);
        let picked = prompt_save_path_with_filter(owner, folder, name, ALL_FILES_SAVE_FILTER, cx);
        let Some(path) = picked.await else {
            return Ok(None);
        };
        cx.background_spawn(async move { runtime.file_in_project(&project_id, &path).map(Some) })
            .await
    }

    fn save_in(&mut self, file: ResourceRef, reason: SaveReason, cx: &mut Context<Self>) {
        if file == self.resource {
            return self.save(reason, cx);
        }
        let (project_id, runtime) = self.project_and_runtime(cx);
        if self.state.read(cx).has_dirty_editor_tab(&project_id, &file) {
            let name = &file.relative_path;
            let words = format!("{name} is open with unsaved text. Save or close it first.");
            return toast(&self.state, words, true, cx);
        }
        let Some(base) = self.doc_base.clone() else {
            return;
        };
        let encoding = self.next_encoding.take().unwrap_or(self.encoding);
        let captured = self.capture_revision();
        let line_ending = self.doc_line_ending.clone();
        let revision = self.copy.next_revision();
        let target_file = file.clone();
        let saved_edit_seq = self.edit_seq;
        self.saving = true;
        self.disk_sync_task = None;
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let (saved, submitted) = cx
                .background_spawn(async move {
                    let content = super::snapshot_cache::materialize_rope_snapshot(&captured);
                    let request = BufferRebaseRequest {
                        resource: target_file,
                        expected_disk: base,
                        line_ending,
                        encoding,
                        content: content.to_string(),
                        revision,
                    };
                    (runtime.save_editor_text_as(&project_id, request), content)
                })
                .await;
            let _ = this.update(cx, |document, cx| {
                document.saving = false;
                document.save_task = None;
                let next_save = document.next_save.take();
                document.keep_copy_soon(cx);
                match saved {
                    Ok(saved) if saved.outcome != "conflict" => {
                        document.encoding = encoding;
                        let saved_to = file.clone();
                        document.move_to(file, cx);
                        document.apply_save_outcome(
                            Ok(sage_gpui_core::runtime::EditorSaveOutcome::Full(saved)),
                            &saved_to,
                            submitted,
                            saved_edit_seq,
                            reason,
                            cx,
                        );
                        document.keep_copy_soon(cx);
                        if let Some(next) = next_save.filter(|_| document.dirty) {
                            document.save(next, cx);
                        }
                    }
                    Ok(_) => {
                        let words = "Could not save: the file changed at the same time. Try again.";
                        document.tell_failure(words.to_owned(), cx);
                    }
                    Err(err) => {
                        let words = format!("Could not save: {}", err.public_message());
                        document.tell_failure(words, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn move_to(&mut self, file: ResourceRef, cx: &mut Context<Self>) {
        let (project_id, from) = (self.project_id.clone(), self.resource.clone());
        cx.emit(DocumentEvent::SavedAs(MovedFile {
            project_id: project_id.clone(),
            from: from.clone(),
            to: file.clone(),
        }));
        self.state.update(cx, |state, cx| {
            state.move_file_tabs(&project_id, &from, &file, cx);
        });
        self.conflict = None;
        self.is_deleted = false;
        let tab_id = editor_tab_id("file", &project_id, &file).0;
        self.follow_moved_file(tab_id, file, cx);
    }
}
