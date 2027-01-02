use std::collections::{HashMap, VecDeque};

use gpui::{Context, Entity, SharedString, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};

use crate::agent::chat_pane::selectable_md::SelectionCapture;

use super::AgentRightPane;
use super::artifact_menus::artifact_menu_popover_id;
pub(super) use super::artifact_model::{
    ArtifactMenuKind, ArtifactViewMode, CommentSide, MAX_DIFF_DISPLAY_LINES,
};
use super::artifact_model::{ArtifactOrigin, suggest_artifact_path_for};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::ui::toast;

const MAX_DRAFTS: usize = 16;
pub(super) const DRAFT_CAP_ERR: &str =
    "Too many unsent artifact drafts (max 16). Send or reset one first.";
const MAX_QUOTE_CHARS: usize = 80;

pub(super) type DraftKey = (String, String);

#[derive(Debug, Clone)]
pub(super) struct ArtifactDraft {
    pub(super) source_markdown: String,
    pub(super) original: String,
    pub(super) edited: String,
    unsaved_comment: (Option<(CommentSide, usize)>, SharedString),
}

impl ArtifactDraft {
    pub(super) fn is_dirty(&self) -> bool {
        self.edited != self.original
    }

    fn is_unused(&self) -> bool {
        let (line, words) = &self.unsaved_comment;
        !self.has_feedback() && (line.is_none() || words.trim().is_empty())
    }

    pub(super) fn has_feedback(&self) -> bool {
        self.is_dirty()
    }
}

pub(super) struct ArtifactEditorState {
    pub(super) mode: ArtifactViewMode,
    pub(super) active_key: Option<DraftKey>,
    pub(super) drafts: HashMap<DraftKey, ArtifactDraft>,
    pub(super) draft_order: VecDeque<DraftKey>,
    pub(super) draft_cap_warned_key: Option<DraftKey>,
    pub(super) editor_input: Entity<TextareaState>,
    pub(super) comment_input: Entity<InputState>,
    pub(super) save_path_input: Entity<InputState>,
    pub(super) commenting_target: Option<(CommentSide, usize)>,
    pub(super) open_menu: Option<ArtifactMenuKind>,
    pub(super) comments_open: bool,
    pub(super) code_gutter_open: bool,
    pub(super) selected_version: Option<u32>,
    pub(super) active_selection: Option<SelectionCapture>,
    pub(super) save_form_open: bool,
    pub(super) pending_overwrite_path: Option<String>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) pending_sync_editor: Option<String>,
    pub(super) pending_sync_save_path: Option<String>,
    pub(super) pending_sync_comment: Option<SharedString>,
    pub(super) suppress_editor_sync: bool,
    pub(super) focus_comment_pending: bool,
    pub(super) focus_save_pending: bool,
    pub(super) focus_editor_pending: bool,
}

impl ArtifactEditorState {
    pub(super) fn draft_for(&self, chat_id: &str, artifact_id: &str) -> Option<&ArtifactDraft> {
        self.drafts
            .get(&(chat_id.to_owned(), artifact_id.to_owned()))
    }

    pub(super) fn touch_draft_order(&mut self, key: &DraftKey) {
        self.draft_order.retain(|k| k != key);
        self.draft_order.push_back(key.clone());
    }

    fn ensure_active_draft(
        &mut self,
        key: &DraftKey,
        markdown: &str,
        suggested_path: String,
        typed_comment: SharedString,
    ) -> Result<(), &'static str> {
        let switched = self.active_key.as_ref() != Some(key);
        if switched
            && let Some(left) = &self.active_key
            && let Some(left) = self.drafts.get_mut(left)
        {
            left.unsaved_comment = (self.commenting_target, typed_comment);
        }
        let mut room = Ok(());
        if let Some(draft) = self.drafts.get_mut(key) {
            if draft.source_markdown != markdown {
                let untouched = !draft.is_dirty() && draft.original == draft.source_markdown;
                markdown.clone_into(&mut draft.source_markdown);
                if untouched {
                    markdown.clone_into(&mut draft.original);
                    markdown.clone_into(&mut draft.edited);
                    if !switched {
                        self.pending_sync_editor = Some(markdown.to_owned());
                    }
                }
            }
            self.touch_draft_order(key);
        } else {
            room = self.evict_oldest_clean_draft();
            if room.is_ok() {
                let draft = ArtifactDraft {
                    source_markdown: markdown.to_owned(),
                    original: markdown.to_owned(),
                    edited: markdown.to_owned(),
                    unsaved_comment: Default::default(),
                };
                self.drafts.insert(key.clone(), draft);
                self.touch_draft_order(key);
            }
        }
        if switched {
            let edited = self.drafts.get(key).map_or(markdown, |d| &d.edited);
            self.pending_sync_editor = Some(edited.to_owned());
            self.pending_sync_save_path = Some(suggested_path);
            self.active_key = Some(key.clone());
            let kept = self.drafts.get(key).map(|d| d.unsaved_comment.clone());
            let (target, words) = kept.unwrap_or_default();
            self.commenting_target = target;
            self.pending_sync_comment = Some(words);
            self.open_menu = None;
            self.active_selection = None;
            self.selected_version = None;
            self.save_form_open = false;
            self.pending_overwrite_path = None;
        }
        room
    }

    pub(super) fn forget_chat(&mut self, chat_id: &str) {
        self.drafts.retain(|(chat, _), _| chat != chat_id);
        self.draft_order.retain(|(chat, _)| chat != chat_id);
    }

    fn evict_oldest_clean_draft(&mut self) -> Result<(), &'static str> {
        while self.drafts.len() >= MAX_DRAFTS {
            let clean = |key: &DraftKey| self.drafts.get(key).is_none_or(ArtifactDraft::is_unused);
            let at = self.draft_order.iter().position(clean);
            let evicted = at.and_then(|at| self.draft_order.remove(at));
            self.drafts.remove(&evicted.ok_or(DRAFT_CAP_ERR)?);
        }
        Ok(())
    }

    pub(super) fn update_active_edited(&mut self, next: String) {
        if let Some(key) = self.active_key.clone()
            && let Some(draft) = self.drafts.get_mut(&key)
        {
            draft.edited = next;
            self.touch_draft_order(&key);
        }
    }
}

pub(super) fn quote_line(text: &str, line: usize) -> String {
    let line = text.lines().nth(line.saturating_sub(1)).unwrap_or_default();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_QUOTE_CHARS {
        line
    } else {
        let start: String = line.chars().take(MAX_QUOTE_CHARS - 1).collect();
        format!("{start}…")
    }
}

impl AgentRightPane {
    pub(super) fn pin_active_artifact(&mut self, cx: &Context<Self>) {
        if self.selected_artifact_id.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let active = self.artifact_editor.active_key.as_ref();
        let active = active.filter(|(chat, _)| state.active_chat_id.as_ref() == Some(chat));
        self.selected_artifact_id = active
            .map(|(_, id)| id.clone())
            .or_else(|| self.resolve_active_artifact(cx).map(|(_, art)| art.id));
    }

    pub(super) fn select_artifact(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected_artifact_id = Some(id);
        self.artifact_editor.selected_version = None;
        self.artifact_editor.open_menu = None;
        self.artifact_editor.active_selection = None;
        self.artifact_annotations.editing_id = None;
        cx.notify();
    }

    pub(super) fn select_artifact_version(&mut self, version: u32, cx: &mut Context<Self>) {
        let ver = version.max(1);
        self.artifact_editor.selected_version = Some(ver);
        self.artifact_editor.open_menu = None;
        if let Some((_, art)) = self.resolve_active_artifact(cx)
            && art.from_db
        {
            self.load_artifact_version_async(art.id, ver, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_artifact_menu(
        &mut self,
        menu: ArtifactMenuKind,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.artifact_editor.open_menu == Some(menu);
        let id = artifact_menu_popover_id(menu);
        self.artifact_editor.open_menu =
            PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx).then_some(menu);
        cx.notify();
    }

    pub(super) fn toggle_artifact_comments(&mut self, cx: &mut Context<Self>) {
        self.artifact_editor.comments_open = !self.artifact_editor.comments_open;
        self.artifact_annotations.focused_id = None;
        self.artifact_editor.open_menu = None;
        cx.notify();
    }

    pub(super) fn open_artifact_save_form(&mut self, cx: &mut Context<Self>) {
        self.artifact_editor.open_menu = None;
        self.artifact_editor.save_form_open = true;
        self.artifact_editor.focus_save_pending = true;
        self.artifact_editor.pending_overwrite_path = None;
        self.pin_active_artifact(cx);
        cx.notify();
    }

    pub(super) fn set_artifact_mode(&mut self, mode: ArtifactViewMode, cx: &mut Context<Self>) {
        if mode != ArtifactViewMode::Preview {
            self.artifact_annotations.stop_dictation_except(None, cx);
            self.pin_active_artifact(cx);
        }
        self.artifact_editor.mode = mode;
        self.artifact_editor.open_menu = None;
        self.artifact_editor.active_selection = None;
        if mode == ArtifactViewMode::Code && !self.artifact_editor.code_gutter_open {
            self.artifact_editor.focus_editor_pending = true;
        }
        cx.notify();
    }

    pub(super) fn open_comments_on(&self, artifact_id: &str) -> usize {
        if self.db_artifacts.details.contains_key(artifact_id) {
            self.artifact_annotations.open_count_for(artifact_id)
        } else {
            self.db_artifacts
                .summary_unresolved_counts
                .get(artifact_id)
                .copied()
                .unwrap_or_else(|| self.artifact_annotations.open_count_for(artifact_id))
        }
    }

    pub(super) fn sync_artifacts_lens(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_db_artifacts_async(cx);
        self.sync_workspace_preview_async(cx);
        self.stop_hidden_dictation(cx);
        if let Some((chat_id, art)) = self.resolve_active_artifact(cx)
            && !matches!(art.origin, ArtifactOrigin::Writing { .. })
        {
            if art.from_db
                && !self.artifact_explorer.open
                && self.db_artifacts.needs_rehydrate(&art.id)
            {
                self.ensure_selected_artifact_hydrated(&art, cx);
                if art.is_metadata_only() {
                    return;
                }
            }
            let chat_changed = (self.artifact_editor.active_key.as_ref())
                .is_some_and(|(previous, _)| *previous != chat_id);
            if chat_changed && self.selected_artifact_id.as_ref() != Some(&art.id) {
                self.selected_artifact_id = None;
            }
            let suggested = suggest_artifact_path_for(&art.title, &art.lang);
            let key = (chat_id, art.id);
            let editor = &mut self.artifact_editor;
            let typed = editor.comment_input.read(cx).value();
            match editor.ensure_active_draft(&key, &art.markdown, suggested, typed) {
                Ok(()) => editor.draft_cap_warned_key = None,
                Err(msg) if editor.draft_cap_warned_key.as_ref() != Some(&key) => {
                    editor.draft_cap_warned_key = Some(key);
                    toast(&self.state, msg, true, cx);
                }
                Err(_) => {}
            }
        }
        let ed = &mut self.artifact_editor;
        if let Some(content) = ed.pending_sync_editor.take() {
            ed.suppress_editor_sync = true;
            ed.editor_input
                .update(cx, |ta, cx| ta.set_value(content, window, cx));
            ed.suppress_editor_sync = false;
        }
        if let Some(path) = ed.pending_sync_save_path.take() {
            ed.save_path_input
                .update(cx, |inp, cx| inp.set_value(path, window, cx));
        }
        if let Some(words) = ed.pending_sync_comment.take() {
            ed.comment_input
                .update(cx, |inp, cx| inp.set_value(words, window, cx));
        }
        if std::mem::take(&mut ed.focus_comment_pending) {
            ed.comment_input.update(cx, |inp, cx| inp.focus(window, cx));
        }
        if std::mem::take(&mut ed.focus_save_pending) {
            ed.save_path_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        if std::mem::take(&mut ed.focus_editor_pending) {
            ed.editor_input.update(cx, |ta, cx| ta.focus(window, cx));
        }
    }
}

impl ArtifactEditorState {
    pub(super) fn subscribe_inputs(
        &self,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) -> [Subscription; 3] {
        [
            cx.subscribe_in(
                &self.editor_input,
                window,
                |this, input, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change)
                        && !this.artifact_editor.suppress_editor_sync
                    {
                        this.pin_active_artifact(cx);
                        this.artifact_editor
                            .update_active_edited(input.read(cx).value().to_string());
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &self.comment_input,
                window,
                |this, _, ev: &InputEvent, w, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.submit_artifact_comment(w, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &self.save_path_input,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change
                        if this.artifact_editor.pending_overwrite_path.take().is_some() =>
                    {
                        cx.notify()
                    }
                    InputEvent::PressEnter { .. } => {
                        this.save_artifact_to_workspace_with_overwrite(false, cx)
                    }
                    _ => {}
                },
            ),
        ]
    }
}
