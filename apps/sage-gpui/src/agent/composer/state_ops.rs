//! Per-chat draft & plan-mode isolation (shared in `WorkbenchState` across panes),
//! cached slash-command catalog, and keyboard navigation (`Up`/`Down`/`Tab`) for `/` and `@`.

use gpui::{Context, Keystroke, Window};
use sage_acp_core::NativeControl;
use sage_domain::project::WorkspaceEntry;

use super::dispatch::{extract_mention_query, resolve_composer_slash_commands};
use super::inline_popovers::{
    SlashAction, filtered_mention_files, parse_sage_builtin_slash, ranked_slash_entries,
    spawn_mention_walk,
};
use super::queued::set_textarea_value_at_end;
use super::{ComposerPopover, ComposerView, MAX_PER_CHAT_DRAFTS, ModelFlyout};
use crate::agent::resolve_slot_chat_id;
use crate::runtime::SlashCommandEntry;

impl ComposerView {
    /// Persists the live textarea text for `self.active_chat_key` into shared `WorkbenchState`
    /// on every change so drafts survive pane swaps, split closes, and archives without data loss.
    pub(super) fn persist_current_draft(&mut self, cx: &mut Context<Self>) {
        let key = self.active_chat_key.clone();
        let text = self.textarea.read(cx).value().to_string();
        self.last_synced_draft = text.clone();
        self.state.update(cx, |s, _| {
            if text.is_empty() {
                s.composer_drafts.remove(&key);
            } else {
                if s.composer_drafts.len() >= MAX_PER_CHAT_DRAFTS
                    && !s.composer_drafts.contains_key(&key)
                {
                    let visible: [&str; 3] = [
                        s.active_chat_id.as_deref().unwrap_or(""),
                        s.split_chats
                            .as_ref()
                            .map(|sp| sp.primary_chat_id.as_str())
                            .unwrap_or(""),
                        s.split_chats
                            .as_ref()
                            .map(|sp| sp.secondary_chat_id.as_str())
                            .unwrap_or(""),
                    ];
                    if let Some(evict) = s
                        .composer_drafts
                        .keys()
                        .find(|k| !visible.contains(&k.as_str()))
                        .or_else(|| s.composer_drafts.keys().next())
                        .cloned()
                    {
                        s.composer_drafts.remove(&evict);
                    }
                }
                s.composer_drafts.insert(key, text);
            }
        });
    }

    /// Reads textarea draft & `plan_mode` from shared `WorkbenchState` (the single source of
    /// truth) without destructive removal, reconciling only when the shared value changed since
    /// this composer's last sync (preserving uncommitted IME composition text across redraws).
    pub(super) fn sync_chat_draft_state(
        &mut self,
        chat_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared_plan = self
            .state
            .read(cx)
            .composer_plan_modes
            .get(chat_key)
            .copied()
            .unwrap_or(false);
        self.plan_mode = shared_plan;
        if self.active_chat_key != chat_key {
            let next_draft = self
                .state
                .read(cx)
                .composer_drafts
                .get(chat_key)
                .cloned()
                .unwrap_or_default();
            self.active_chat_key = chat_key.to_owned();
            self.last_synced_draft = next_draft.clone();
            self.active_popover = None;
            self.model_flyout = ModelFlyout::None;
            self.flyout_from_hover = false;
            self.confirm_full_access = false;
            self.creating_branch = false;
            self.inline_selected_idx = 0;
            self.inline_navigated = false;
            set_textarea_value_at_end(&self.textarea, next_draft, window, cx);
        } else {
            // Reconcile only when shared state diverged from what this composer last synced
            // (never compare against live textarea value, which would wipe uncommitted IME text).
            let shared_draft = self
                .state
                .read(cx)
                .composer_drafts
                .get(chat_key)
                .cloned()
                .unwrap_or_default();
            if shared_draft != self.last_synced_draft {
                self.last_synced_draft = shared_draft.clone();
                set_textarea_value_at_end(&self.textarea, shared_draft, window, cx);
            }
        }
        let restored = self
            .state
            .update(cx, |s, _| s.restored_drafts.remove(chat_key));
        if let Some(prompt) = restored {
            let current = self.textarea.read(cx).value().to_string();
            let combined = if current.trim().is_empty() {
                prompt
            } else {
                format!("{prompt}\n\n{current}")
            };
            set_textarea_value_at_end(&self.textarea, combined, window, cx);
            self.persist_current_draft(cx);
        }
        let voice_text = self.state.update(cx, |s, _| {
            if s.voice_dictation_insert
                .as_ref()
                .is_some_and(|(cid, _)| cid == chat_key)
            {
                s.voice_dictation_insert.take().map(|(_, text)| text)
            } else {
                None
            }
        });
        if let Some(spoken) = voice_text {
            let current = self.textarea.read(cx).value().to_string();
            let combined = if current.trim().is_empty() {
                spoken
            } else if current.ends_with(char::is_whitespace) {
                format!("{current}{spoken}")
            } else {
                format!("{current} {spoken}")
            };
            set_textarea_value_at_end(&self.textarea, combined, window, cx);
            self.persist_current_draft(cx);
        }
    }

    /// Refreshes cached slash commands only when chat, project, session, harness, live rev,
    /// or probed draft-command revision changes.
    pub(super) fn refresh_slash_cache_if_needed(&mut self, cx: &Context<Self>) {
        if self.active_popover != Some(ComposerPopover::Slash) {
            return;
        }
        let s = self.state.read(cx);
        let chat_id = resolve_slot_chat_id(s, self.slot);
        let chat_key = chat_id
            .as_deref()
            .unwrap_or(crate::state::DRAFT_CHAT_KEY)
            .to_owned();
        let project_id = s.active_project.as_ref().map(|p| p.id.clone());
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let harness_id = s
            .harness_for_chat(&chat_key)
            .map(|h| h.id.clone())
            .or_else(|| s.selected_harness().map(|h| h.id.clone()))
            .or_else(|| s.selected_harness_id.clone())
            .unwrap_or_default();
        let (sid, live_rev) = match loaded {
            Some(l) => {
                let sid = l.page.current_session_id.as_ref();
                let epoch = sid.and_then(|cur| {
                    l.page
                        .sessions
                        .as_slice()
                        .iter()
                        .find(|se| &se.id == cur)
                        .and_then(|se| se.runtime_epoch)
                });
                let rev = s.runtime.live_commands_revision(
                    Some(l.view.project_id.as_str()),
                    Some(l.view.chat_id.as_str()),
                    sid.map(|id| id.as_str()),
                    epoch,
                );
                (sid.map(|id| id.as_str().to_owned()), rev)
            }
            None => (None, 0),
        };
        let key = (
            chat_id,
            project_id,
            sid,
            harness_id,
            live_rev,
            s.draft_commands_rev,
        );
        if self.cached_slash_key.as_ref() != Some(&key) {
            self.cached_slash_commands = resolve_composer_slash_commands(s, &chat_key, loaded);
            self.cached_slash_key = Some(key);
        }
    }

    /// Handles `Up`/`Down`/`Tab` before GPUI key-bound actions (`MoveUp`, `MoveDown`, focus `Tab`).
    /// `Enter` is intentionally NOT handled here so `InputEvent::PressEnter` runs once without
    /// double-firing `send_or_queue`.
    pub(super) fn handle_inline_keystroke(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            self.active_popover,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        ) {
            return false;
        }
        if ks.modifiers.control
            || ks.modifiers.alt
            || ks.modifiers.platform
            || ks.modifiers.function
        {
            return false;
        }
        let count = self.inline_item_count(cx);
        if count == 0 {
            return ks.key.as_str() == "tab" && !ks.modifiers.shift;
        }
        match ks.key.as_str() {
            "up" => {
                self.inline_selected_idx = self.inline_selected_idx.saturating_sub(1);
                self.inline_navigated = true;
                self.slash_scroll.scroll_to_item(self.inline_selected_idx);
                cx.notify();
                true
            }
            "down" => {
                self.inline_selected_idx = (self.inline_selected_idx + 1).min(count - 1);
                self.inline_navigated = true;
                self.slash_scroll.scroll_to_item(self.inline_selected_idx);
                cx.notify();
                true
            }
            "tab" if !ks.modifiers.shift => {
                self.accept_inline_selection(false, window, cx);
                true
            }
            _ => false,
        }
    }

    fn inline_item_count(&self, cx: &Context<Self>) -> usize {
        let draft = self.textarea.read(cx).value().to_string();
        match self.active_popover {
            Some(ComposerPopover::Slash) => {
                ranked_slash_entries(&draft, &self.cached_slash_commands).len()
            }
            Some(ComposerPopover::Mention) => {
                let q = extract_mention_query(&draft).unwrap_or("");
                filtered_mention_files(q, &self.mention_files).len()
            }
            _ => 0,
        }
    }

    pub(super) fn accept_inline_selection(
        &mut self,
        from_enter: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.textarea.read(cx).value().to_string();
        match self.active_popover {
            Some(ComposerPopover::Slash) => {
                let picked = ranked_slash_entries(&draft, &self.cached_slash_commands)
                    .get(self.inline_selected_idx)
                    .copied()
                    .cloned();
                if let Some(entry) = picked {
                    if !from_enter && !entry.is_sage_builtin && entry.hint.is_some() {
                        let cmd = format!("/{} ", entry.name.trim_start_matches('/'));
                        self.set_draft(&cmd, win, cx);
                    } else {
                        self.activate_slash_entry(&entry, win, cx);
                    }
                } else {
                    self.send_or_queue(win, cx);
                }
            }
            Some(ComposerPopover::Mention) => {
                let q = extract_mention_query(&draft).unwrap_or("");
                let picked = filtered_mention_files(q, &self.mention_files)
                    .get(self.inline_selected_idx)
                    .map(|e| e.resource.relative_path.clone());
                if let Some(rel) = picked {
                    self.insert_mention(&rel, win, cx);
                } else {
                    self.send_or_queue(win, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn activate_slash_entry(
        &mut self,
        entry: &SlashCommandEntry,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cmd_name = entry.name.trim_start_matches('/');
        let slash_text = format!("/{cmd_name}");
        if entry.is_sage_builtin
            && let Some(act) = parse_sage_builtin_slash(&slash_text)
        {
            self.apply_slash(act, win, cx);
            return;
        }
        if let Some(ctrl) = entry.native_control {
            match ctrl {
                NativeControl::ModelPicker => {
                    self.replace_draft("", win, cx);
                    self.active_popover = Some(ComposerPopover::Model);
                    self.model_flyout = ModelFlyout::None;
                    self.state
                        .update(cx, |s, cx| s.ensure_selected_models_cached(cx));
                    cx.notify();
                    return;
                }
                NativeControl::EffortPicker => {
                    self.replace_draft("", win, cx);
                    self.active_popover = Some(ComposerPopover::Model);
                    self.model_flyout = ModelFlyout::Effort;
                    self.state
                        .update(cx, |s, cx| s.ensure_selected_models_cached(cx));
                    cx.notify();
                    return;
                }
                NativeControl::AccessMenu => {
                    let active_turn = {
                        let s = self.state.read(cx);
                        resolve_slot_chat_id(s, self.slot).is_some_and(|cid| s.is_chat_busy(&cid))
                    };
                    if active_turn {
                        self.state.update(cx, |s, cx| {
                            s.push_toast(
                                "Wait for the current turn to finish before changing access mode.",
                                false,
                            );
                            cx.notify();
                        });
                        self.replace_draft("", win, cx);
                        self.close_popover(win, cx);
                        return;
                    }
                    self.replace_draft("", win, cx);
                    self.active_popover = Some(ComposerPopover::Access);
                    cx.notify();
                    return;
                }
                NativeControl::UsagePanel => {
                    self.apply_slash(SlashAction::Usage, win, cx);
                    return;
                }
                NativeControl::GoalEditor => {
                    self.set_draft("/goal ", win, cx);
                    return;
                }
                NativeControl::NewChat => {
                    self.apply_slash(SlashAction::New, win, cx);
                    return;
                }
                _ => {}
            }
        }
        if entry.hint.as_deref().is_some_and(|h| !h.trim().is_empty()) {
            self.set_draft(&format!("{slash_text} "), win, cx);
        } else {
            self.submit_slash_command(&slash_text, win, cx);
        }
    }

    pub(super) fn sync_inline_popovers(&mut self, cx: &mut Context<Self>) {
        let text = self.textarea.read(cx).value().to_string();
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            self.active_popover = Some(ComposerPopover::Slash);
            self.refresh_slash_cache_if_needed(cx);
        } else if extract_mention_query(&text).is_some() {
            self.active_popover = Some(ComposerPopover::Mention);
            self.mention_task = spawn_mention_walk(
                &self.state,
                &mut self.mention_project_id,
                &mut self.mention_walked_project_id,
                &mut self.mention_loading,
                &mut self.mention_files,
                cx,
            )
            .or(self.mention_task.take());
        } else if matches!(
            self.active_popover,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        ) {
            self.active_popover = None;
        }
        cx.notify();
    }

    pub(super) fn finish_mention_walk(
        &mut self,
        req_pid: &str,
        entries: Option<Vec<WorkspaceEntry>>,
        cx: &mut Context<Self>,
    ) {
        if self.mention_project_id.as_deref() == Some(req_pid) {
            if let Some(files) = entries {
                self.mention_files = files;
            }
            self.mention_walked_project_id = Some(req_pid.to_owned());
            self.mention_loading = false;
            self.mention_task = None;
            cx.notify();
        }
    }
}
