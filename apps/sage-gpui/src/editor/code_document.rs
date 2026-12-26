use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, EntityId, EventEmitter, SharedString, Subscription, Task,
    WeakEntity,
};
use gpui_component::Rope;
use sage_domain::editor::{DocumentVersion, FileDiff, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskFileStat, LargeFileProfile};

use crate::state::{ActiveOverlay, WorkbenchState};

use super::active_code::resolve_doc_target;
use super::code_options::{
    LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, inspect_rope_large_file, rope_eq_str,
};
use super::code_tab::CodeTabView;
use super::symbols::DocumentSymbol;
use super::symbols::lsp_bridge::{LspDocStream, lsp_doc_symbols};

const TYPING_PAUSE: Duration = Duration::from_millis(250);

/// Zero-copy `Rope` backing for `CodeDocument`, keeping `contains(char)` and `Display`
/// compatible with sibling modules without allocating full-file `String`s on keystrokes.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct DocumentRope(pub(super) Rope);

impl DocumentRope {
    pub(super) fn contains(&self, ch: char) -> bool {
        self.0.chunks().any(|chunk| chunk.contains(ch))
    }
}

impl Deref for DocumentRope {
    type Target = Rope;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for DocumentRope {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Display for DocumentRope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.chunks() {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

pub(super) struct MovedFile {
    pub(super) project_id: String,
    pub(super) from: ResourceRef,
    pub(super) to: ResourceRef,
}

pub(super) enum DocumentEvent {
    Edited {
        source_view: EntityId,
        revision: u64,
    },
    GutterChanged,
    SavedAs(MovedFile),
}

pub(super) struct CodeDocument {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) text: DocumentRope,
    pub(super) loaded_shared: Option<SharedString>,
    pub(super) display_override: Option<SharedString>,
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
    auto_save_rules: (u64, bool),
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FileChange {
    Indent { size: usize, spaces: bool },
    LineEnding(&'static str),
    Encoding(TextEncoding),
    Language(&'static str),
}

#[derive(Default)]
pub(super) struct ChosenForFile {
    pub(super) indent: Option<(usize, bool)>,
    pub(super) language: Option<&'static str>,
    pub(super) revision: u64,
}

#[derive(Default)]
pub(super) struct UnsavedCopy {
    pub(super) latest_revision: Arc<AtomicU64>,
    pub(super) waiting_since: Option<Instant>,
    pub(super) task: Option<Task<()>>,
    pub(super) exists: bool,
    pub(super) told_failure: Option<String>,
}

impl UnsavedCopy {
    pub(super) fn loaded(&mut self, revision: u64, exists: bool) {
        self.latest_revision.fetch_max(revision, Ordering::AcqRel);
        self.exists = exists;
    }

    pub(super) fn next_revision(&mut self) -> u64 {
        self.task = None;
        self.waiting_since = None;
        self.latest_revision.fetch_add(1, Ordering::AcqRel) + 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SaveReason {
    Auto,
    Asked,
    Closing,
}

impl EventEmitter<DocumentEvent> for CodeDocument {}

impl CodeDocument {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_git_rev, last_save_rev, seen_rules) = {
            let st = state.read(cx);
            (
                st.git_revision,
                st.editor_save_revision,
                (
                    st.editor_settings_revision,
                    st.overlay == Some(ActiveOverlay::ConfirmQuit),
                ),
            )
        };
        let state_sub = cx.observe(&state, |doc, state, cx| {
            let rules = {
                let st = state.read(cx);
                (
                    st.editor_settings_revision,
                    st.overlay == Some(ActiveOverlay::ConfirmQuit),
                )
            };
            if std::mem::replace(&mut doc.auto_save_rules, rules) != rules {
                doc.auto_save_soon(cx);
            }
            let st = state.read(cx);
            doc.lsp
                .check_saved(st, &doc.resource, &doc.text.0, doc.saving, doc.dirty);
        });
        let quit_sub = cx.on_app_quit(|doc, cx| {
            doc.keep_untitled_at_quit(cx);
            doc.lsp.close();
            async {}
        });
        let lsp = LspDocStream::new(
            state.read(cx).runtime.clone(),
            project_id.clone(),
            last_save_rev,
        );
        let mut document = Self {
            state,
            tab_id,
            project_id,
            resource,
            text: DocumentRope::default(),
            loaded_shared: None,
            display_override: None,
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
            auto_save_rules: seen_rules,
            _subscriptions: [state_sub, quit_sub],
        };
        document.spawn_load_document(cx);
        document.refresh_git_gutter(cx);
        document
    }

    pub(super) fn replace_text(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.text = DocumentRope(Rope::from(text.as_ref()));
        self.loaded_shared = Some(text);
        self.content_revision = self.content_revision.wrapping_add(1);
        self.loads += 1;
        self.sync_lsp_loaded(false, cx);
        self.read_symbols(cx);
    }

    pub(super) fn sync_lsp_loaded(&mut self, user_initiated: bool, cx: &mut Context<Self>) {
        let target = resolve_doc_target(self.state.read(cx), &self.project_id, &self.resource);
        if target != self.lsp.target() || self.large_file.plain_text {
            self.lsp_gen.fetch_add(1, Ordering::AcqRel);
        }
        self.lsp.sync_loaded(
            target,
            &self.text.0,
            self.large_file.plain_text,
            user_initiated,
        );
    }

    pub(super) fn read_symbols(&mut self, cx: &mut Context<Self>) {
        if self.large_file.plain_text || self.text.len() > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES {
            self.symbols_task = None;
            self.symbols = Some(Vec::new());
            self.symbols_arc = Some(Arc::from([]));
            return;
        }
        let (text, path, target, rt, is_typing) = (
            self.text.0.clone(),
            self.resource.relative_path.clone(),
            self.lsp.target(),
            self.state.read(cx).runtime.clone(),
            self.symbols.is_some(),
        );
        self.symbols_task = Some(cx.spawn(async move |this, cx| {
            if is_typing {
                cx.background_executor().timer(TYPING_PAUSE).await;
            }
            let symbols = cx
                .background_spawn(lsp_doc_symbols(rt, target, text, path))
                .await;
            let _ = this.update(cx, |doc, cx| {
                doc.symbols_arc = Some(Arc::from(symbols.as_slice()));
                doc.symbols = Some(symbols);
                cx.notify();
            });
        }));
    }

    pub(super) fn edit(
        &mut self,
        text: Rope,
        edited_in: WeakEntity<CodeTabView>,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            return;
        }
        self.text = DocumentRope(text);
        self.loaded_shared = None;
        self.display_override = None;
        self.content_revision = self.content_revision.wrapping_add(1);
        self.large_file = inspect_rope_large_file(&self.text, self.large_file.max_line_bytes);
        let (source_view, revision) = (edited_in.entity_id(), self.content_revision);
        self.last_edited_in = edited_in;
        self.lsp.mark_awaiting_save();
        self.lsp.on_edited(&self.text.0, self.large_file.plain_text);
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
        if self.dirty != dirty {
            self.dirty = dirty;
            self.sync_tab_dirty(dirty, cx);
        }
        self.auto_save_soon(cx);
        self.keep_copy_soon(cx);
    }

    pub(super) fn follow_moved_file(
        &mut self,
        tab_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        if self.resource == resource {
            return;
        }
        self.tab_id = tab_id;
        let old = std::mem::replace(&mut self.resource, resource);
        self.lsp.close();
        self.lsp_gen.fetch_add(1, Ordering::AcqRel);
        self.disk_sync_task = None;
        self.sync_lsp_loaded(false, cx);
        self.read_symbols(cx);
        self.refresh_git_gutter(cx);
        if self.loading || self.load_error.is_some() {
            self.spawn_load_document(cx);
            return;
        }
        if self.saving {
            return;
        }
        self.forget_stored_text(old, cx);
        self.keep_copy_soon(cx);
        if self.conflict.take().is_some() && !std::mem::take(&mut self.is_deleted) {
            self.save(SaveReason::Asked, cx);
        }
    }

    pub(super) const fn can_save(&self) -> bool {
        self.dirty && !self.saving && self.load_error.is_none()
    }

    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) {
        self.lsp.mark_awaiting_save();
        self.disk_sync_task = None;
        self.save(SaveReason::Asked, cx);
    }

    pub(super) fn save_and_close(&mut self, cx: &mut Context<Self>) {
        self.lsp.mark_awaiting_save();
        self.disk_sync_task = None;
        self.save(SaveReason::Closing, cx);
    }

    pub(super) fn ask_to_revert(&mut self, ask: bool, cx: &mut Context<Self>) {
        self.confirm_revert = ask;
        self.auto_save_soon(cx);
        cx.notify();
    }
}
