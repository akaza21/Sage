//! Agent Mode Composer dock: harmonized input card, calm `Work in` footer outside card,
//! cascading Harness -> Model -> Effort selector, searchable project picker, and `/` commands.

mod actions;
mod attachment_io;
mod attachments;
mod branch_menu;
mod branch_ops;
mod context_popover;
pub(crate) mod dispatch;
mod footer;
mod inline_popovers;
mod location_menus;
mod model_flyouts;
mod model_menu;
mod model_menu_parts;
mod pill;
mod popover_router;
mod popovers;
mod project_menu;
mod queued;
mod render_view;
mod state_ops;

use gpui::{
    Context, Entity, FocusHandle, Focusable, MouseButton, ScrollHandle, Subscription, Task, Window,
    prelude::*,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_domain::project::WorkspaceEntry;
use sage_git::LocalBranchList;

use self::attachments::clipboard_image_on_paste;
use self::project_menu::project_matches_query;
use self::queued::set_textarea_value_at_end;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::runtime::SlashCommandEntry;
use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

pub use self::inline_popovers::ranked_slash_entries;

pub(super) const MAX_PER_CHAT_DRAFTS: usize = 16;

type SlashCacheKey = (
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    u64,
    u64,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agent) enum ComposerPopover {
    Plus,
    Model,
    Context,
    Device,
    Project,
    Branch,
    Access,
    Slash,
    Mention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelFlyout {
    None,
    More,
    Older,
    Effort,
}

pub(super) struct ComposerView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    pub(super) focus_handle: FocusHandle,
    pub(super) textarea: Entity<TextareaState>,
    pub(super) project_filter_input: Entity<InputState>,
    pub(super) branch_filter_input: Entity<InputState>,
    pub(super) new_branch_input: Entity<InputState>,
    pub(super) branch_list: Option<LocalBranchList>,
    pub(super) branch_loading: bool,
    pub(super) creating_branch: bool,
    pub(super) branch_task: Option<Task<()>>,
    pub(super) slash_scroll: ScrollHandle,
    pub(super) active_popover: Option<ComposerPopover>,
    pub(super) dismissed_popover: Option<ComposerPopover>,
    pub(super) model_flyout: ModelFlyout,
    pub(super) flyout_from_hover: bool,
    pub(super) confirm_full_access: bool,
    pub(super) focused: bool,
    pub(super) plan_mode: bool,
    pub(super) inline_selected_idx: usize,
    pub(super) inline_navigated: bool,
    pub(super) active_chat_key: String,
    pub(super) last_synced_draft: String,
    pub(super) cached_slash_key: Option<SlashCacheKey>,
    pub(super) cached_slash_commands: Vec<SlashCommandEntry>,
    pub(super) mention_files: Vec<WorkspaceEntry>,
    pub(super) mention_project_id: Option<String>,
    pub(super) mention_walked_project_id: Option<String>,
    pub(super) last_observed_project_id: Option<String>,
    pub(super) mention_loading: bool,
    pub(super) mention_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ComposerView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_key =
            resolve_slot_chat_id(state.read(cx), slot).unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let initial_pid = state.read(cx).active_project.as_ref().map(|p| p.id.clone());
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Ask anything, @ to mention, / for commands")
        });
        let project_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search projects…"));
        let branch_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search branches…"));
        let new_branch_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("feat/my-branch"));
        let state_sub = cx.observe(&state, |this, st, cx| {
            let pid = st.read(cx).active_project.as_ref().map(|p| p.id.clone());
            if this.last_observed_project_id != pid {
                this.last_observed_project_id = pid;
                this.mention_files.clear();
                this.mention_project_id = None;
                this.mention_walked_project_id = None;
                this.mention_loading = false;
                this.mention_task = None;
                this.branch_list = None;
                this.branch_loading = false;
                this.branch_task = None;
            }
            cx.notify();
        });
        let filter_sub =
            cx.subscribe_in(
                &project_filter_input,
                window,
                |this, _, ev, win, cx| match ev {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => {
                        let needle = this
                            .project_filter_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_lowercase();
                        let top_pid = this
                            .state
                            .read(cx)
                            .projects
                            .iter()
                            .find(|p| project_matches_query(p, &needle))
                            .map(|p| p.id.clone());
                        if let Some(pid) = top_pid {
                            this.state
                                .update(cx, |s, cx| s.attach_active_chat_to_project(&pid, cx));
                            this.close_popover(win, cx);
                        }
                    }
                    _ => {}
                },
            );
        let branch_filter_sub = cx.subscribe_in(&branch_filter_input, window, |_, _, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let new_branch_sub = cx.subscribe_in(&new_branch_input, window, |this, _, ev, win, cx| {
            if matches!(ev, InputEvent::PressEnter { .. })
                && let Some(rid) = this
                    .state
                    .read(cx)
                    .repositories
                    .roots
                    .first()
                    .map(|r| r.root_id.clone())
            {
                this.submit_create_branch(rid, win, cx);
            }
        });
        let input_sub = cx.subscribe_in(&textarea, window, |this, _, ev, win, cx| match ev {
            InputEvent::Change => {
                this.persist_current_draft(cx);
                this.sync_inline_popovers(cx);
            }
            InputEvent::PressEnter { shift, .. } if !shift => {
                if matches!(
                    this.active_popover,
                    Some(ComposerPopover::Slash | ComposerPopover::Mention)
                ) {
                    this.accept_inline_selection(true, win, cx);
                } else {
                    this.send_or_queue(win, cx);
                }
            }
            InputEvent::Focus => {
                this.focused = true;
                this.focus_slot_chat(cx);
                cx.notify();
            }
            InputEvent::Blur => {
                this.focused = false;
                cx.notify();
            }
            _ => {}
        });
        let ta_focus = textarea.read(cx).focus_handle(cx);
        let weak_self = cx.weak_entity();
        let key_sub = cx.intercept_keystrokes(move |event, win, cx| {
            if !ta_focus.is_focused(win) {
                return;
            }
            if let Some(clip_img) = clipboard_image_on_paste(&event.keystroke, cx)
                && weak_self
                    .update(cx, |this, cx| this.attach_clipboard_image(clip_img, cx))
                    .unwrap_or(false)
            {
                cx.stop_propagation();
                return;
            }
            if weak_self
                .update(cx, |this, cx| {
                    this.handle_inline_keystroke(&event.keystroke, win, cx)
                })
                .unwrap_or(false)
            {
                cx.stop_propagation();
            }
        });
        Self {
            state,
            slot,
            focus_handle: cx.focus_handle(),
            textarea,
            project_filter_input,
            branch_filter_input,
            new_branch_input,
            branch_list: None,
            branch_loading: false,
            creating_branch: false,
            branch_task: None,
            slash_scroll: ScrollHandle::new(),
            active_popover: None,
            dismissed_popover: None,
            model_flyout: ModelFlyout::None,
            flyout_from_hover: false,
            confirm_full_access: false,
            focused: false,
            plan_mode: false,
            inline_selected_idx: 0,
            inline_navigated: false,
            active_chat_key: initial_key,
            last_synced_draft: String::new(),
            cached_slash_key: None,
            cached_slash_commands: Vec::new(),
            mention_files: Vec::new(),
            mention_project_id: None,
            mention_walked_project_id: None,
            last_observed_project_id: initial_pid,
            mention_loading: false,
            mention_task: None,
            _subscriptions: vec![
                state_sub,
                filter_sub,
                branch_filter_sub,
                new_branch_sub,
                input_sub,
                key_sub,
            ],
        }
    }

    pub(super) fn focus_slot_chat(&self, cx: &mut Context<Self>) {
        if let Some(cid) = resolve_slot_chat_id(self.state.read(cx), self.slot) {
            self.state.update(cx, |s, cx| s.focus_visible_chat(cid, cx));
        }
    }

    pub(super) fn replace_draft(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            let old_key = self.active_chat_key.clone();
            let cur_key = resolve_slot_chat_id(self.state.read(cx), self.slot)
                .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
            self.active_chat_key = cur_key.clone();
            self.state.update(cx, |s, _| {
                s.composer_drafts.remove(&old_key);
                s.composer_drafts.remove(&cur_key);
            });
            self.textarea
                .update(cx, |ta, cx| ta.set_value("", window, cx));
        } else {
            set_textarea_value_at_end(&self.textarea, text.to_owned(), window, cx);
        }
        self.persist_current_draft(cx);
    }

    pub(super) fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_draft(text, window, cx);
        self.close_popover(window, cx);
    }

    pub(super) fn set_model_flyout(
        &mut self,
        flyout: ModelFlyout,
        from_hover: bool,
        cx: &mut Context<Self>,
    ) {
        let next_hover = from_hover && flyout != ModelFlyout::None;
        if self.model_flyout != flyout || self.flyout_from_hover != next_hover {
            self.model_flyout = flyout;
            self.flyout_from_hover = next_hover;
            cx.notify();
        }
    }

    pub(super) fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover_silent(cx);
        let fh = self.textarea.focus_handle(cx);
        window.focus(&fh, cx);
    }

    pub(super) fn close_popover_silent(&mut self, cx: &mut Context<Self>) {
        self.active_popover = None;
        self.model_flyout = ModelFlyout::None;
        self.flyout_from_hover = false;
        self.confirm_full_access = false;
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
        cx.notify();
    }

    pub(super) fn dismiss_popover_outside(&mut self, button: MouseButton, cx: &mut Context<Self>) {
        if let Some(prev) = self.active_popover.take() {
            self.model_flyout = ModelFlyout::None;
            self.flyout_from_hover = false;
            self.confirm_full_access = false;
            self.inline_selected_idx = 0;
            self.inline_navigated = false;
            self.dismissed_popover = (button == MouseButton::Left).then_some(prev);
            cx.notify();
        }
    }

    pub(in crate::agent) fn toggle_popover(
        &mut self,
        target: ComposerPopover,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dismissed_popover == Some(target) {
            self.dismissed_popover = None;
            let fh = self.textarea.focus_handle(cx);
            window.focus(&fh, cx);
            return;
        }
        self.focus_slot_chat(cx);
        self.dismissed_popover = None;
        self.model_flyout = ModelFlyout::None;
        self.confirm_full_access = false;
        self.active_popover = if self.active_popover == Some(target) {
            let fh = self.textarea.focus_handle(cx);
            window.focus(&fh, cx);
            None
        } else {
            if target == ComposerPopover::Model {
                let ckey = resolve_slot_chat_id(self.state.read(cx), self.slot)
                    .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
                self.state.update(cx, |s, cx| {
                    if let Some(hid) = s.harness_for_chat(&ckey).map(|h| h.id.clone()) {
                        if s.cached_models_for_harness(&hid).is_empty() {
                            s.request_harness_models_async(hid, cx);
                        }
                    } else {
                        s.ensure_selected_models_cached(cx);
                    }
                });
                window.focus(&self.focus_handle, cx);
            } else if target == ComposerPopover::Project {
                self.project_filter_input.update(cx, |inp, cx| {
                    inp.set_value("", window, cx);
                    inp.focus(window, cx);
                });
            } else if target == ComposerPopover::Branch {
                self.open_branch_popover(window, cx);
            } else {
                window.focus(&self.focus_handle, cx);
            }
            Some(target)
        };
        cx.notify();
    }
}
