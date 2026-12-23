//! Per-chat draft & plan-mode isolation (shared in `WorkbenchState` across panes),
//! cached slash-command catalog, and keyboard navigation (`Up`/`Down`/`Tab`) for `/` and `@`.

use gpui::{Context, Keystroke, Window};
use sage_acp_core::NativeControl;
use sage_domain::project::WorkspaceEntry;

use super::dispatch::{
    extract_mention_at_cursor, resolve_composer_slash_commands, slash_scroll_child_index,
};
use super::inline_popovers::{
    SlashAction, filtered_mention_files, parse_sage_builtin_slash, ranked_slash_entries,
    spawn_mention_walk,
};
use super::queued::{
    replace_mention_at_cursor, set_textarea_value_at_cursor, set_textarea_value_at_end,
};
use super::target::slot_project;
use super::{ComposerPopover, ComposerView, MAX_PER_CHAT_DRAFTS, ModelFlyout};
use crate::agent::{resolve_slot_chat_id, slot_chat_key};
use crate::runtime::SlashCommandEntry;
use crate::state::NEW_THREAD_KEY;
use crate::ui::toast;

impl ComposerView {
    /// Persists the live textarea text for `self.active_chat_key` into shared `WorkbenchState`
    /// on every change so drafts survive pane swaps, split closes, and archives without data loss.
    pub(super) fn persist_current_draft(&mut self, cx: &mut Context<Self>) {
        let key = self.active_chat_key.clone();
        let text = self.textarea.read(cx).value().to_string();
        self.last_synced_draft = text.clone();
        self.state.update(cx, |s, cx| {
            s.save_unsent_work_soon(cx);
            if text.is_empty() {
                s.composer_drafts.remove(&key);
                return;
            }
            if s.composer_drafts.len() >= MAX_PER_CHAT_DRAFTS
                && !s.composer_drafts.contains_key(&key)
            {
                let split = s.split_chats.as_ref();
                let visible = [
                    s.active_chat_id.as_deref().unwrap_or(""),
                    split.map(|sp| sp.primary_chat_id.as_str()).unwrap_or(""),
                    split.map(|sp| sp.secondary_chat_id.as_str()).unwrap_or(""),
                    NEW_THREAD_KEY,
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
        });
    }

    pub(super) fn sync_chat_draft_state(
        &mut self,
        chat_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (shared_plan, shared_draft) = {
            let s = self.state.read(cx);
            (
                s.composer_plan_modes
                    .get(chat_key)
                    .copied()
                    .unwrap_or(false),
                s.composer_drafts.get(chat_key).cloned().unwrap_or_default(),
            )
        };
        self.plan_mode = shared_plan;
        if self.active_chat_key != chat_key {
            self.active_chat_key = chat_key.to_owned();
            self.last_synced_draft = shared_draft.clone();
            self.active_popover = None;
            self.browsing_harness_id = None;
            self.project_anchor_hero = false;
            self.access_change_notice = None;
            self.model_flyout = ModelFlyout::None;
            self.flyout_from_hover = false;
            self.confirm_full_access = false;
            self.creating_branch = false;
            self.inline_selected_idx = 0;
            self.inline_navigated = false;
            set_textarea_value_at_end(&self.textarea, shared_draft, window, cx);
        } else if shared_draft != self.last_synced_draft {
            self.last_synced_draft = shared_draft.clone();
            set_textarea_value_at_end(&self.textarea, shared_draft, window, cx);
        }
        let (restored, voice_text) = self.state.update(cx, |s, _| {
            let restored = s.restored_drafts.remove(chat_key);
            let voice = s
                .voice_dictation_insert
                .as_ref()
                .is_some_and(|(cid, _)| cid == chat_key)
                .then(|| s.voice_dictation_insert.take().map(|(_, text)| text))
                .flatten();
            (restored, voice)
        });
        if let Some(prompt) = restored {
            let cur = self.textarea.read(cx).value().to_string();
            let next = if cur.trim().is_empty() {
                prompt
            } else {
                format!("{prompt}\n\n{cur}")
            };
            set_textarea_value_at_end(&self.textarea, next, window, cx);
            self.persist_current_draft(cx);
        }
        if let Some(spoken) = voice_text {
            let cur = self.textarea.read(cx).value().to_string();
            let next = crate::state::append_voice_transcript(&cur, &spoken);
            set_textarea_value_at_end(&self.textarea, next, window, cx);
            self.persist_current_draft(cx);
        }
    }

    pub(super) fn refresh_slash_cache_if_needed(&mut self, cx: &Context<Self>) {
        if self.active_popover != Some(ComposerPopover::Slash) {
            return;
        }
        let s = self.state.read(cx);
        let chat_id = resolve_slot_chat_id(s, self.slot);
        let chat_key = &slot_chat_key(s, self.slot);
        let project_id = slot_project(s, self.slot).map(|project| project.id);
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let harness_id = s
            .harness_for_chat(chat_key)
            .or_else(|| s.selected_harness())
            .map(|h| h.id.clone())
            .or_else(|| s.selected_harness_id.clone())
            .unwrap_or_default();
        let (sid, live_rev) = loaded.map_or((None, 0), |l| {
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
        });
        let key = (
            chat_id.clone(),
            project_id,
            sid,
            harness_id,
            live_rev,
            s.draft_commands_rev,
        );
        if self.cached_slash_key.as_ref() != Some(&key) {
            self.cached_slash_commands = resolve_composer_slash_commands(s, chat_key, loaded);
            self.cached_slash_key = Some(key);
        }
    }

    pub(super) fn handle_inline_keystroke(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = matches!(
            self.active_popover,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        );
        let m = ks.modifiers;
        if !open || m.control || m.alt || m.platform || m.function {
            return false;
        }
        let count = self.inline_item_count(cx);
        if count == 0 {
            return ks.key.as_str() == "tab" && !m.shift;
        }
        match ks.key.as_str() {
            "up" | "down" => {
                self.inline_selected_idx = if ks.key.as_str() == "up" {
                    self.inline_selected_idx.saturating_sub(1)
                } else {
                    (self.inline_selected_idx + 1).min(count - 1)
                };
                self.inline_navigated = true;
                self.scroll_inline_selection(cx);
                cx.notify();
                true
            }
            "tab" if !m.shift => {
                self.accept_inline_selection(false, window, cx);
                true
            }
            _ => false,
        }
    }

    fn scroll_inline_selection(&self, cx: &Context<Self>) {
        if self.active_popover == Some(ComposerPopover::Slash) {
            let draft = self.textarea.read(cx).value().to_string();
            let child_idx = slash_scroll_child_index(
                &draft,
                &self.cached_slash_commands,
                self.inline_selected_idx,
            );
            self.slash_scroll.scroll_to_item(child_idx);
        }
    }

    fn inline_item_count(&self, cx: &Context<Self>) -> usize {
        let ta = self.textarea.read(cx);
        let draft = ta.value().to_string();
        let cursor = ta.selected_range().end;
        match self.active_popover {
            Some(ComposerPopover::Slash) => {
                ranked_slash_entries(&draft, &self.cached_slash_commands).len()
            }
            Some(ComposerPopover::Mention) => {
                let q = extract_mention_at_cursor(&draft, cursor)
                    .map(|(_, _, q)| q)
                    .unwrap_or("");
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
        let (draft, cursor) = {
            let ta = self.textarea.read(cx);
            (ta.value().to_string(), ta.selected_range().end)
        };
        match self.active_popover {
            Some(ComposerPopover::Slash) => {
                let picked = ranked_slash_entries(&draft, &self.cached_slash_commands)
                    .get(self.inline_selected_idx)
                    .copied()
                    .cloned();
                if let Some(entry) = picked {
                    if !from_enter {
                        let cmd = format!("/{} ", entry.name.trim_start_matches('/'));
                        self.set_draft(&cmd, win, cx);
                    } else {
                        self.activate_slash_entry(&entry, win, cx);
                    }
                } else {
                    self.send_or_queue(false, win, cx);
                }
            }
            Some(ComposerPopover::Mention) => {
                let q = extract_mention_at_cursor(&draft, cursor)
                    .map(|(_, _, q)| q)
                    .unwrap_or("");
                let picked = filtered_mention_files(q, &self.mention_files)
                    .get(self.inline_selected_idx)
                    .map(|e| e.resource.relative_path.clone());
                if let Some(rel) = picked {
                    self.insert_mention_at_cursor(&rel, win, cx);
                } else {
                    self.send_or_queue(false, win, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn insert_mention_at_cursor(
        &mut self,
        rel_path: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (cur, cursor) = {
            let ta = self.textarea.read(cx);
            (ta.value().to_string(), ta.selected_range().end)
        };
        if cursor >= cur.len() {
            self.insert_mention(rel_path, win, cx);
            return;
        }
        let (next, next_cursor) = replace_mention_at_cursor(&cur, cursor, rel_path);
        set_textarea_value_at_cursor(&self.textarea, next, next_cursor, win, cx);
        self.persist_current_draft(cx);
        self.close_popover(win, cx);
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
                NativeControl::ModelPicker | NativeControl::EffortPicker => {
                    self.replace_draft("", win, cx);
                    self.active_popover = Some(ComposerPopover::Model);
                    self.model_flyout = if ctrl == NativeControl::EffortPicker {
                        ModelFlyout::Effort
                    } else {
                        ModelFlyout::None
                    };
                    self.state
                        .update(cx, |s, cx| s.ensure_selected_models_cached(cx));
                    cx.notify();
                    return;
                }
                NativeControl::AccessMenu => {
                    let busy = {
                        let s = self.state.read(cx);
                        resolve_slot_chat_id(s, self.slot).is_some_and(|cid| s.is_chat_busy(&cid))
                    };
                    self.replace_draft("", win, cx);
                    if busy {
                        toast(
                            &self.state,
                            "Wait for the current turn to finish before changing access mode.",
                            false,
                            cx,
                        );
                        self.close_popover(win, cx);
                    } else {
                        self.active_popover = Some(ComposerPopover::Access);
                        cx.notify();
                    }
                    return;
                }
                NativeControl::UsagePanel => return self.apply_slash(SlashAction::Usage, win, cx),
                NativeControl::GoalEditor => return self.set_draft("/goal ", win, cx),
                NativeControl::NewChat => return self.apply_slash(SlashAction::New, win, cx),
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
        let (text, cursor) = {
            let ta = self.textarea.read(cx);
            (ta.value().to_string(), ta.selected_range().end)
        };
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            self.active_popover = Some(ComposerPopover::Slash);
            self.refresh_slash_cache_if_needed(cx);
        } else if extract_mention_at_cursor(&text, cursor).is_some() {
            self.active_popover = Some(ComposerPopover::Mention);
            self.mention_task = spawn_mention_walk(
                &self.state,
                self.slot,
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
