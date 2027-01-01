//! Per-chat draft & plan-mode isolation (shared in `WorkbenchState` across panes),
//! cached slash-command catalog, and keyboard navigation (`Up`/`Down`/`Tab`) for `/` and `@`.

use gpui::{AppContext as _, Context, Keystroke, Window};
use sage_acp_core::NativeControl;
use sage_core::error::AppResult;

use super::branch_ops::NewBranch;
use super::dispatch::{resolve_composer_slash_commands, slash_scroll_child_index};
use super::inline_popovers::{
    SlashAction, extract_mention_at_cursor, filtered_mention_files, parse_sage_builtin_slash,
    ranked_slash_entries,
};
use super::queued::{
    replace_mention_at_cursor, set_textarea_value_at_cursor, set_textarea_value_at_end,
};
use super::target::slot_project;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::{resolve_slot_chat_id, slot_chat_key};
use sage_gpui_core::runtime::SlashCommandEntry;
use sage_gpui_core::state::{append_voice_transcript, composer::mention_path};

fn mention_query(draft: &str, cursor: usize) -> &str {
    extract_mention_at_cursor(draft, cursor).map_or("", |(_, _, query)| query)
}

impl ComposerView {
    /// Persists the live textarea text for `self.active_chat_key` into shared `WorkbenchState`
    /// on every change so drafts survive pane swaps, split closes, and archives without data loss.
    pub(super) fn persist_current_draft(&mut self, cx: &mut Context<Self>) {
        let key = self.active_chat_key.clone();
        let text = self.textarea.read(cx).value().to_string();
        self.last_synced_draft = text.clone();
        self.state
            .update(cx, |s, cx| s.set_composer_draft(&key, text, cx));
    }

    pub(super) fn sync_chat_draft_state(
        &mut self,
        chat_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = self.state.read(cx);
        self.plan_mode = s.composer_plan_modes.get(chat_key) == Some(&true);
        let shared_draft = s.composer_drafts.get(chat_key).cloned().unwrap_or_default();
        if self.active_chat_key != chat_key {
            self.active_chat_key = chat_key.to_owned();
            self.reset_menus();
            self.access_change_notice = None;
            self.new_branch = NewBranch::Closed;
        } else if shared_draft == self.last_synced_draft {
            return self.insert_waiting_text(chat_key, window, cx);
        }
        self.last_synced_draft.clone_from(&shared_draft);
        set_textarea_value_at_end(&self.textarea, shared_draft, window, cx);
        self.insert_waiting_text(chat_key, window, cx);
    }

    fn insert_waiting_text(&mut self, chat_key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (restored, spoken) = self.state.update(cx, |s, _| {
            let insert = &mut s.voice_dictation_insert;
            let spoken = insert.take_if(|(chat, _)| chat == chat_key);
            (s.restored_drafts.remove(chat_key), spoken)
        });
        if restored.is_none() && spoken.is_none() {
            return;
        }
        let mut text = self.textarea.read(cx).value().to_string();
        if let Some(prompt) = restored {
            text = if text.trim().is_empty() {
                prompt
            } else {
                format!("{prompt}\n\n{text}")
            };
        }
        if let Some((_, spoken)) = spoken {
            text = append_voice_transcript(&text, &spoken);
        }
        set_textarea_value_at_end(&self.textarea, text, window, cx);
        self.persist_current_draft(cx);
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
            let rev = s.runtime.live_commands_revision(
                Some(l.view.project_id.as_str()),
                Some(l.view.chat_id.as_str()),
                sid.map(|id| id.as_str()),
                (l.page.current_session()).and_then(|session| session.runtime_epoch),
            );
            (sid.map(|id| id.as_str().to_owned()), rev)
        });
        let ids = [chat_id, project_id, sid];
        let key = (ids, harness_id, live_rev, s.draft_commands_rev);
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

    fn text_and_cursor(&self, cx: &Context<Self>) -> (String, usize) {
        let text = self.textarea.read(cx);
        (text.value().to_string(), text.selected_range().end)
    }

    fn inline_item_count(&self, cx: &Context<Self>) -> usize {
        let (draft, cursor) = self.text_and_cursor(cx);
        match self.active_popover {
            Some(ComposerPopover::Slash) => {
                ranked_slash_entries(&draft, &self.cached_slash_commands).len()
            }
            Some(ComposerPopover::Mention) => {
                let q = mention_query(&draft, cursor);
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
        let (draft, cursor) = self.text_and_cursor(cx);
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
                let q = mention_query(&draft, cursor);
                let picked = filtered_mention_files(q, &self.mention_files)
                    .get(self.inline_selected_idx)
                    .map(ToString::to_string);
                if let Some(path) = picked {
                    self.insert_mention_at_cursor(&path, win, cx);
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
        let (cur, cursor) = self.text_and_cursor(cx);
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
                    self.replace_draft("", win, cx);
                    if self.refuses_access_change(cx) {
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
        let (text, cursor) = self.text_and_cursor(cx);
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            self.active_popover = Some(ComposerPopover::Slash);
            self.refresh_slash_cache_if_needed(cx);
        } else if extract_mention_at_cursor(&text, cursor).is_some() {
            if self.active_popover.replace(ComposerPopover::Mention)
                != Some(ComposerPopover::Mention)
            {
                self.mention_walked_project_id = None;
            }
            self.read_mention_files(cx);
        } else if matches!(
            self.active_popover,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        ) {
            self.active_popover = None;
        }
        cx.notify();
    }

    fn read_mention_files(&mut self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let Some(project) = slot_project(s, self.slot) else {
            return;
        };
        let runtime = s.runtime.clone();
        if self.mention_project_id.as_ref() != Some(&project.id) {
            self.mention_files.clear();
            self.mention_walked_project_id = None;
        } else if self.mention_loading
            || self.mention_walked_project_id.as_ref() == Some(&project.id)
        {
            return;
        }
        self.mention_project_id = Some(project.id.clone());
        self.mention_loading = true;
        let id = project.id.clone();
        let paths = cx.background_spawn(async move {
            let project = runtime.project_summary(&id)?;
            let Some((files, _)) = runtime.list_workspace_files_bounded(&id)? else {
                return Ok(None);
            };
            let paths = files
                .iter()
                .map(|file| mention_path(Some(&project), &file.resource));
            Ok(Some(paths.collect()))
        });
        self.mention_task = Some(cx.spawn(async move |this, cx| {
            let paths = paths.await;
            let _ = this.update(cx, |c, cx| {
                c.finish_mention_walk(&project.id, paths, cx);
            });
        }));
    }

    fn finish_mention_walk(
        &mut self,
        req_pid: &str,
        paths: AppResult<Option<Vec<String>>>,
        cx: &mut Context<Self>,
    ) {
        if self.mention_project_id.as_deref() == Some(req_pid) {
            self.mention_loading = false;
            self.mention_task = None;
            match paths {
                Ok(Some(files)) => {
                    self.mention_files = files;
                    self.mention_walked_project_id = Some(req_pid.to_owned());
                }
                Ok(None) if self.active_popover == Some(ComposerPopover::Mention) => {
                    self.read_mention_files(cx);
                }
                Ok(None) | Err(_) => {}
            }
            cx.notify();
        }
    }
}
