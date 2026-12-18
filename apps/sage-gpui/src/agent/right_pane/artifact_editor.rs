//! Harness-agnostic editable artifact draft state, bounded diff rows, UI state ops, and sync.

use std::collections::{HashMap, VecDeque};

use gpui::{Context, Entity, Task, Window};
use gpui_component::input::{InputState, TextareaState};
use similar::{ChangeTag, TextDiff};

use crate::agent::chat_pane::selectable_md::SelectionCapture;

use super::AgentRightPane;
pub(super) use super::artifact_model::{
    ArtifactComment, ArtifactMenuKind, ArtifactViewMode, CommentSide, MAX_DIFF_DISPLAY_LINES,
};
use crate::ui::toast;

pub(super) const MAX_COMMENTS: usize = 32;
pub(super) const MAX_DRAFTS: usize = 16;
pub(super) const DRAFT_CAP_ERR: &str =
    "Too many unsent artifact drafts (max 16). Send or reset one first.";
const MAX_QUOTE_CHARS: usize = 80;

pub(super) type DraftKey = (String, String);

#[derive(Debug, Clone)]
pub(super) struct ArtifactDraft {
    pub(super) source_markdown: String,
    pub(super) original: String,
    pub(super) edited: String,
    pub(super) comments: Vec<ArtifactComment>,
}

impl ArtifactDraft {
    pub(super) fn is_dirty(&self) -> bool {
        self.edited != self.original
    }

    pub(super) fn has_feedback(&self) -> bool {
        self.is_dirty() || !self.comments.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffRowKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffRow {
    pub(super) kind: DiffRowKind,
    pub(super) old_line: Option<usize>,
    pub(super) new_line: Option<usize>,
    pub(super) text: String,
}

impl DiffRow {
    pub(super) fn comment_target(&self) -> (CommentSide, usize) {
        if self.kind == DiffRowKind::Removed {
            (CommentSide::Old, self.old_line.unwrap_or(1))
        } else {
            (
                CommentSide::New,
                self.new_line.or(self.old_line).unwrap_or(1),
            )
        }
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
    pub(super) commenting_quote: Option<String>,
    pub(super) open_menu: Option<ArtifactMenuKind>,
    pub(super) comments_open: bool,
    pub(super) code_gutter_open: bool,
    pub(super) selected_version: Option<u32>,
    pub(super) active_selection: Option<SelectionCapture>,
    pub(super) save_form_open: bool,
    pub(super) pending_overwrite_path: Option<String>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) next_comment_id: u64,
    pub(super) pending_sync_editor: Option<String>,
    pub(super) pending_sync_save_path: Option<String>,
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
        if let Some(pos) = self.draft_order.iter().position(|k| k == key) {
            if let Some(existing) = self.draft_order.remove(pos) {
                self.draft_order.push_back(existing);
            }
        } else if self.drafts.contains_key(key) {
            self.draft_order.push_back(key.clone());
        }
    }

    pub(super) fn ensure_active_draft(
        &mut self,
        chat_id: &str,
        art_id: &str,
        markdown: &str,
        suggested_path: String,
    ) -> Result<(), &'static str> {
        let key = (chat_id.to_owned(), art_id.to_owned());
        let switched = self.active_key.as_ref() != Some(&key);
        let mut cap_err = None;
        if let Some(existing) = self.drafts.get_mut(&key) {
            if existing.source_markdown != markdown {
                let untouched =
                    !existing.is_dirty() && existing.original == existing.source_markdown;
                existing.source_markdown = markdown.to_owned();
                if untouched {
                    existing.original = markdown.to_owned();
                    existing.edited = markdown.to_owned();
                    if !switched {
                        self.pending_sync_editor = Some(markdown.to_owned());
                    }
                }
            }
            self.touch_draft_order(&key);
        } else if let Err(err) = evict_oldest_clean_draft(&mut self.drafts, &mut self.draft_order) {
            cap_err = Some(err);
        } else {
            let md = markdown.to_owned();
            self.draft_order.push_back(key.clone());
            self.drafts.insert(
                key.clone(),
                ArtifactDraft {
                    source_markdown: md.clone(),
                    original: md.clone(),
                    edited: md,
                    comments: Vec::new(),
                },
            );
        }
        if switched {
            let edited = self
                .drafts
                .get(&key)
                .map_or_else(|| markdown.to_owned(), |d| d.edited.clone());
            self.active_key = Some(key);
            self.commenting_target = None;
            self.commenting_quote = None;
            self.open_menu = None;
            self.active_selection = None;
            self.selected_version = None;
            self.save_form_open = false;
            self.pending_overwrite_path = None;
            self.pending_sync_editor = Some(edited);
            self.pending_sync_save_path = Some(suggested_path);
        }
        cap_err.map_or(Ok(()), Err)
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

pub(super) fn evict_oldest_clean_draft(
    drafts: &mut HashMap<DraftKey, ArtifactDraft>,
    order: &mut VecDeque<DraftKey>,
) -> Result<(), &'static str> {
    while drafts.len() >= MAX_DRAFTS {
        let Some(pos) = order
            .iter()
            .position(|k| drafts.get(k).is_none_or(|d| !d.has_feedback()))
        else {
            return Err(DRAFT_CAP_ERR);
        };
        if let Some(evicted) = order.remove(pos) {
            drafts.remove(&evicted);
        }
    }
    Ok(())
}

/// Computes a bounded line-by-line unified diff between original agent output and user edits.
pub(super) fn build_unified_diff(original: &str, edited: &str) -> Vec<DiffRow> {
    TextDiff::from_lines(original, edited)
        .iter_all_changes()
        .take(MAX_DIFF_DISPLAY_LINES)
        .map(|change| DiffRow {
            kind: match change.tag() {
                ChangeTag::Equal => DiffRowKind::Context,
                ChangeTag::Insert => DiffRowKind::Added,
                ChangeTag::Delete => DiffRowKind::Removed,
            },
            old_line: change.old_index().map(|i| i + 1),
            new_line: change.new_index().map(|i| i + 1),
            text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
        })
        .collect()
}

pub(super) fn extract_comment_quote(
    original: &str,
    edited: &str,
    side: CommentSide,
    line: usize,
) -> String {
    let src = if side == CommentSide::Old {
        original
    } else {
        edited
    };
    line.checked_sub(1)
        .and_then(|i| src.lines().nth(i))
        .map(|l| clamp_quote(l.trim()))
        .unwrap_or_default()
}

pub(super) fn clamp_quote(line: &str) -> String {
    let single_line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= MAX_QUOTE_CHARS {
        single_line
    } else {
        let prefix: String = single_line.chars().take(MAX_QUOTE_CHARS - 1).collect();
        format!("{prefix}…")
    }
}

impl AgentRightPane {
    pub(super) fn pin_active_artifact(&mut self, cx: &Context<Self>) {
        if self.selected_artifact_id.is_some() {
            return;
        }
        let active_id = self
            .artifact_editor
            .active_key
            .as_ref()
            .and_then(|(cid, aid)| {
                (self.state.read(cx).active_chat_id.as_deref() == Some(cid.as_str()))
                    .then(|| aid.clone())
            });
        if let Some(aid) = active_id {
            self.selected_artifact_id = Some(aid);
        } else if let Some((_, art)) = self.resolve_active_artifact(cx) {
            self.selected_artifact_id = Some(art.id);
        }
    }

    pub(super) fn select_artifact(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected_artifact_id = Some(id);
        self.artifact_editor.selected_version = None;
        self.artifact_editor.open_menu = None;
        self.artifact_editor.active_selection = None;
        self.artifact_annotations.composer = None;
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
        let id = super::artifact_menus::artifact_menu_popover_id(menu);
        self.artifact_editor.open_menu =
            crate::popover::PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx)
                .then_some(menu);
        cx.notify();
    }

    pub(super) fn close_artifact_menus(&mut self, cx: &mut Context<Self>) {
        if self.artifact_editor.open_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn toggle_artifact_comments(&mut self, cx: &mut Context<Self>) {
        self.artifact_editor.comments_open = !self.artifact_editor.comments_open;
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

    pub(super) fn sync_artifact_editor(
        &mut self,
        active: Option<(String, String, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((chat_id, art_id, markdown, suggested_path)) = active {
            if self
                .artifact_editor
                .active_key
                .as_ref()
                .is_some_and(|(prev_chat, _)| prev_chat != &chat_id)
                && self.selected_artifact_id.as_deref() != Some(art_id.as_str())
            {
                self.selected_artifact_id = None;
            }
            let key = (chat_id.clone(), art_id.clone());
            match self.artifact_editor.ensure_active_draft(
                &chat_id,
                &art_id,
                &markdown,
                suggested_path,
            ) {
                Ok(()) => self.artifact_editor.draft_cap_warned_key = None,
                Err(msg) => {
                    if self.artifact_editor.draft_cap_warned_key.as_ref() != Some(&key) {
                        self.artifact_editor.draft_cap_warned_key = Some(key);
                        toast(&self.state, msg, true, cx);
                    }
                }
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
