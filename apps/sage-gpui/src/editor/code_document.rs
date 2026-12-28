use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task, WeakEntity,
};
use gpui_component::Rope;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::editor::{DocumentVersion, FileDiff, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskFileStat, LargeFileProfile};

use crate::runtime::LspRuntime;
use crate::state::{ActiveOverlay, WorkbenchState};

use super::active_code::resolve_doc_target;
use super::code_options::{
    LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, LockedText, inspect_and_chunk_display,
    inspect_rope_after_edit, rope_eq, rope_eq_str,
};
use super::code_tab::CodeTabView;
use super::code_tab_follow::changed_ranges_rope;
use super::code_tab_state::{HistoryUpdate, TabUndoHistory};
use super::symbols::DocumentSymbol;
pub(crate) use super::symbols::lsp_bridge::definitions::FileChange;
pub(super) use super::symbols::lsp_bridge::definitions::{
    ChosenForFile, DocumentEvent, DocumentRope, MovedFile, SaveReason, UnsavedCopy,
};
use super::symbols::lsp_bridge::definitions::{
    is_external_definition_resource, read_external_definition_text,
};
use super::symbols::lsp_bridge::{LspDocStream, lsp_doc_symbols};

const TYPING_PAUSE: Duration = Duration::from_millis(250);

pub(super) struct CodeDocument {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) text: DocumentRope,
    pub(super) loaded_shared: Option<SharedString>,
    pub(super) display_override: Option<LockedText>,
    pub(super) long_lines_editable: bool,
    pub(super) large_file: LargeFileProfile,
    pub(super) content_revision: u64,
    pub(super) last_disk_stat: Option<DiskFileStat>,
    pub(super) symbols: Option<Vec<DocumentSymbol>>,
    pub(super) symbols_arc: Option<Arc<[DocumentSymbol]>>,
    symbols_task: Option<Task<()>>,
    pub(super) lsp: LspDocStream,
    pub(super) lsp_gen: Arc<AtomicU64>,
    pub(super) loads: u64,
    pub(super) last_edited_in: WeakEntity<CodeTabView>,
    pub(super) saved_content: SharedString,
    pub(super) doc_base: Option<DocumentVersion>,
    pub(super) conflict: Option<DocumentVersion>,
    pub(super) doc_line_ending: String,
    pub(super) encoding: TextEncoding,
    pub(super) next_encoding: Option<TextEncoding>,
    pub(super) saved_line_ending: String,
    pub(super) chosen: ChosenForFile,
    pub(super) doc_revision: u64,
    pub(super) edit_seq: u64,
    pub(super) confirm_revert: bool,
    pub(super) is_deleted: bool,
    pub(super) unreadable: Option<String>,
    pub(super) dirty: bool,
    pub(super) saving: bool,
    pub(super) next_save: Option<SaveReason>,
    pub(super) loading: bool,
    pub(super) load_error: Option<String>,
    pub(super) last_diff: Option<FileDiff>,
    pub(super) last_git_rev: u64,
    pub(super) last_save_rev: u64,
    pub(super) last_doc_rev: u64,
    pub(super) disk_stale: bool,
    pub(super) load_task: Option<Task<()>>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) save_as_task: Option<Task<()>>,
    pub(super) gutter_task: Option<Task<()>>,
    pub(super) disk_sync_task: Option<Task<()>>,
    pub(super) auto_save_task: Option<Task<()>>,
    pub(super) auto_save_failed: bool,
    pub(super) failure_messages: Vec<u64>,
    pub(super) copy: UnsavedCopy,
    pub(super) asked_to_close: bool,
    pub(super) read_only: bool,
    pub(super) undo_history: TabUndoHistory,
    auto_save_rules: (u64, bool),
    lsp_sync_sig: (u64, bool),
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DocumentEvent> for CodeDocument {}

impl CodeDocument {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        undo_history: TabUndoHistory,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_git_rev, last_save_rev, rev, mode, rt) = {
            let st = state.read(cx);
            (
                st.git_revision,
                st.editor_save_revision,
                st.editor_settings_revision,
                (
                    st.overlay == Some(ActiveOverlay::ConfirmQuit),
                    st.window_mode == WorkbenchWindowMode::Editor,
                ),
                st.runtime.clone(),
            )
        };
        let (seen_rules, seen_lsp) = ((rev, mode.0), (rev, mode.1));
        let ext_path = is_external_definition_resource(&resource).then(|| {
            rt.lsp()
                .external_definition_path(&project_id, &resource)
                .unwrap_or_else(|| PathBuf::from(&resource.relative_path))
        });
        let read_only =
            ext_path.is_some() || rt.lsp().is_read_only_resource(&project_id, &resource);
        let state_sub = cx.observe(&state, |doc, state, cx| doc.on_state_changed(state, cx));
        let quit_sub = cx.on_app_quit(|doc, cx| {
            doc.lsp.close();
            doc.finish_at_quit(cx)
        });
        let lsp = LspDocStream::new(rt, project_id.clone(), last_save_rev);
        let mut document = Self {
            state,
            tab_id,
            project_id,
            resource,
            text: DocumentRope::default(),
            loaded_shared: None,
            display_override: None,
            long_lines_editable: false,
            large_file: LargeFileProfile::default(),
            content_revision: 0,
            last_disk_stat: None,
            symbols: None,
            symbols_arc: None,
            symbols_task: None,
            lsp,
            lsp_gen: Arc::new(AtomicU64::new(1)),
            loads: 0,
            last_edited_in: WeakEntity::new_invalid(),
            saved_content: SharedString::default(),
            doc_base: None,
            conflict: None,
            doc_line_ending: "none".into(),
            encoding: TextEncoding::default(),
            next_encoding: None,
            saved_line_ending: "none".into(),
            chosen: ChosenForFile::default(),
            doc_revision: 0,
            edit_seq: 0,
            confirm_revert: false,
            is_deleted: false,
            unreadable: None,
            dirty: false,
            saving: false,
            next_save: None,
            loading: true,
            load_error: None,
            last_diff: None,
            last_git_rev,
            last_save_rev,
            last_doc_rev: 0,
            disk_stale: false,
            load_task: None,
            save_task: None,
            save_as_task: None,
            gutter_task: None,
            disk_sync_task: None,
            auto_save_task: None,
            auto_save_failed: false,
            failure_messages: Vec::new(),
            copy: UnsavedCopy::default(),
            asked_to_close: false,
            read_only,
            undo_history,
            auto_save_rules: seen_rules,
            lsp_sync_sig: seen_lsp,
            _subscriptions: [state_sub, quit_sub],
        };
        if let Some(path) = ext_path {
            document.spawn_load_external(path, cx);
        } else {
            document.spawn_load_document(cx);
            document.refresh_git_gutter(cx);
        }
        document
    }

    fn on_state_changed(&mut self, state: Entity<WorkbenchState>, cx: &mut Context<Self>) {
        let (rules, lsp_sig, reopened) = {
            let st = state.read(cx);
            let rev = st.editor_settings_revision;
            (
                (rev, st.overlay == Some(ActiveOverlay::ConfirmQuit)),
                (rev, st.window_mode == WorkbenchWindowMode::Editor),
                st.is_tab_opened_again(&self.tab_id),
            )
        };
        if std::mem::replace(&mut self.auto_save_rules, rules) != rules {
            self.auto_save_soon(cx);
        }
        if std::mem::replace(&mut self.lsp_sync_sig, lsp_sig) != lsp_sig {
            self.sync_lsp_loaded(false, cx);
        }
        if self.load_error.is_some() && reopened {
            self.sync_from_disk_on_git_change(cx);
        }
        if state.read(cx).is_quitting() {
            self.keep_before_quit(cx);
        }
        let st = state.read(cx);
        self.lsp
            .check_saved(st, &self.resource, &self.text.0, self.saving, self.dirty);
    }

    fn spawn_load_external(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.loading = true;
        self.load_task = Some(self.file_work(
            move |_, _, _| {
                let text = read_external_definition_text(&path)?;
                let (lf, disp) = inspect_and_chunk_display(&text);
                Ok((text, lf, disp))
            },
            |view, res: Result<_, String>, cx| {
                (view.loading, view.load_task) = (false, None);
                match res {
                    Ok((text, lf, disp)) => {
                        let shared = SharedString::from(text);
                        view.load_error = None;
                        view.take_size(lf, disp);
                        view.saved_content = shared.clone();
                        view.replace_text(shared, cx);
                    }
                    Err(err) => view.load_error = Some(err),
                }
            },
            cx,
        ));
    }

    pub(super) fn take_size(&mut self, large_file: LargeFileProfile, locked: Option<LockedText>) {
        self.large_file = large_file;
        self.display_override = locked;
        if self.long_lines_editable {
            self.unlock_long_lines();
        }
    }

    const fn unlock_long_lines(&mut self) {
        self.long_lines_editable |= self.large_file.chunked_single_line;
        self.large_file.chunked_single_line = false;
    }

    pub(super) fn edit_long_lines(&mut self, cx: &mut Context<Self>) {
        self.unlock_long_lines();
        self.display_override = None;
        self.loads += 1;
        cx.notify();
    }

    pub(super) fn replace_text(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.text = DocumentRope(Rope::from(text.as_ref()));
        if !self.large_file.chunked_single_line {
            self.display_override = None;
        }
        self.undo_history.validate_or_clear(&self.text.0);
        self.loaded_shared = Some(text);
        self.content_revision = self.content_revision.wrapping_add(1);
        self.loads += 1;
        self.sync_lsp_loaded(false, cx);
        self.read_symbols(cx);
    }

    pub(super) fn sync_lsp_loaded(&mut self, user_initiated: bool, cx: &mut Context<Self>) {
        let st = self.state.read(cx);
        let mode = LspRuntime::mode_from_editor_settings(&st.editor_settings);
        let target = resolve_doc_target(st, &self.project_id, &self.resource);
        if target != self.lsp.target() || self.large_file.plain_text {
            self.lsp_gen.fetch_add(1, Ordering::AcqRel);
        }
        let plain = self.large_file.plain_text;
        self.lsp
            .sync_loaded(target, &self.text.0, plain, mode, user_initiated);
    }

    pub(super) fn read_symbols(&mut self, cx: &mut Context<Self>) {
        if self.large_file.plain_text || self.text.len() > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES {
            (self.symbols_task, self.symbols, self.symbols_arc) =
                (None, Some(Vec::new()), Some(Arc::from([])));
            return;
        }
        let st = self.state.read(cx);
        let (text, path, target, rt, is_typing) = (
            self.text.0.clone(),
            self.resource.relative_path.clone(),
            self.lsp.target().map(|target| (target, self.lsp.sync())),
            st.runtime.clone(),
            self.symbols.is_some(),
        );
        self.symbols_task = Some(cx.spawn(async move |this, cx| {
            if is_typing {
                cx.background_executor().timer(TYPING_PAUSE).await;
            }
            let syms = cx
                .background_spawn(lsp_doc_symbols(rt, target, text, path))
                .await;
            let _ = this.update(cx, |doc, cx| {
                doc.symbols_arc = Some(Arc::from(syms.as_slice()));
                doc.symbols = Some(syms);
                cx.notify();
            });
        }));
    }

    pub(super) const fn is_display_locked(&self) -> bool {
        self.large_file.chunked_single_line || self.display_override.is_some()
    }

    pub(super) const fn is_edit_locked(&self) -> bool {
        self.read_only || self.is_display_locked()
    }

    pub(super) fn edit(
        &mut self,
        text: Rope,
        edited_in: WeakEntity<CodeTabView>,
        history: HistoryUpdate,
        cx: &mut Context<Self>,
    ) {
        if self.loading
            || self.read_only
            || (self.is_display_locked() && history != HistoryUpdate::None)
            || rope_eq(&self.text.0, &text)
        {
            return;
        }
        let ranges = (history != HistoryUpdate::None
            || text.len() > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES)
            .then(|| changed_ranges_rope(&self.text.0, &text));
        let was_plain = self.large_file.plain_text;
        self.large_file =
            inspect_rope_after_edit(&text, ranges.as_ref().map(|r| &r.1), self.large_file);
        if let Some(ranges) = ranges {
            self.undo_history
                .apply_update(history, &self.text.0, &text, ranges);
        }
        self.text = DocumentRope(text);
        self.loaded_shared = None;
        self.display_override = None;
        self.unlock_long_lines();
        self.content_revision = self.content_revision.wrapping_add(1);
        let (source_view, revision) = (edited_in.entity_id(), self.content_revision);
        self.last_edited_in = edited_in;
        self.lsp.mark_awaiting_save();
        if was_plain && !self.large_file.plain_text {
            self.sync_lsp_loaded(false, cx);
        } else {
            self.lsp.on_edited(&self.text.0, self.large_file.plain_text);
        }
        self.note_change(cx);
        self.read_symbols(cx);
        cx.emit(DocumentEvent::Edited {
            source_view,
            revision,
        });
        cx.notify();
    }

    pub(super) fn note_change(&mut self, cx: &mut Context<Self>) {
        self.confirm_revert = false;
        let dirty = self.has_other_line_ending()
            || self.text.len() != self.saved_content.len()
            || !rope_eq_str(&self.text, &self.saved_content);
        if !dirty && self.conflict.take().is_some() {
            self.disk_stale = true;
        }
        if dirty || self.dirty {
            self.edit_seq = self.edit_seq.wrapping_add(1);
            self.disk_sync_task = None;
        }
        if std::mem::replace(&mut self.dirty, dirty) != dirty {
            self.sync_tab_dirty(dirty, cx);
        }
        self.auto_save_soon(cx);
        self.keep_copy_soon(cx);
    }

    pub(super) const fn can_save(&self) -> bool {
        !self.read_only && self.dirty && !self.saving && self.load_error.is_none()
    }

    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) {
        self.save_user_initiated(SaveReason::Asked, cx);
    }

    pub(super) fn save_and_close(&mut self, cx: &mut Context<Self>) {
        self.save_user_initiated(SaveReason::Closing, cx);
    }

    fn save_user_initiated(&mut self, reason: SaveReason, cx: &mut Context<Self>) {
        if !self.read_only {
            self.lsp.mark_awaiting_save();
            self.disk_sync_task = None;
            self.save(reason, cx);
        }
    }

    pub(super) fn ask_to_revert(&mut self, ask: bool, cx: &mut Context<Self>) {
        self.confirm_revert = ask;
        self.auto_save_soon(cx);
        cx.notify();
    }
}
