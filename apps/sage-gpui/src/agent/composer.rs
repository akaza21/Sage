//! Agent Mode Composer dock: harmonized input card, calm `Work in` footer outside card,
//! cascading Harness -> Model -> Effort selector, searchable project picker, and `/` commands.

mod actions;
mod attachment_io;
pub(in crate::agent) mod attachment_names;
mod attachments;
mod branch_menu;
mod branch_ops;
mod carried_summary;
mod citation_chips;
mod citation_popover;
pub(super) mod context_popover;
pub(crate) mod dispatch;
mod footer;
mod inline_popovers;
mod location_menus;
mod model_drill;
mod model_flyouts;
mod model_menu;
mod model_menu_parts;
pub(super) mod outdated_banner;
mod pill;
mod pill_tail;
mod popover_router;
mod popovers;
mod project_menu;
mod queued;
mod render_view;
mod state_ops;
mod target;
mod voice_bar;
mod waiting_messages;

use std::rc::Rc;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, ScrollHandle, Subscription, Task, WeakEntity,
    Window, prelude::*,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_git::LocalBranchList;

use self::carried_summary::CarriedEditor;
use self::project_menu::project_matches_query;
use self::queued::set_textarea_value_at_end;
use self::target::{slot_project, slot_repositories};
use super::{ChatPane, ChatSlot, resolve_slot_chat_id, slot_chat_key};
use crate::runtime::SlashCommandEntry;
use crate::state::WorkbenchState;

pub use self::footer::{FooterLayoutSpec, resolve_footer_layout};
pub use self::inline_popovers::ranked_slash_entries;
pub use self::model_flyouts::composer_bar_harnesses;
pub(in crate::agent) use self::project_menu::render_hero_project_popover;
pub(in crate::agent) use self::voice_bar::{
    dictated_words, redraw_while_dictating, render_scrolling_waveform, round_button,
};
pub use self::voice_bar::{split_voice_display_segments, voice_active_word_color};

pub(in crate::agent) type EditCitationCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

type SlashCacheKey = ([Option<String>; 3], String, u64, u64);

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
    Citations,
    Carried,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelFlyout {
    None,
    More,
    Older,
    Effort,
}

pub(crate) struct ComposerView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    pane: WeakEntity<ChatPane>,
    pub(super) focus_handle: FocusHandle,
    pub(super) menu_focus: FocusHandle,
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
    pub(super) browsing_harness_id: Option<String>,
    pub(super) model_flyout: ModelFlyout,
    pub(super) flyout_from_hover: bool,
    pub(super) confirm_full_access: bool,
    pub(super) access_change_notice: Option<String>,
    pub(super) project_anchor_hero: bool,
    pub(super) focused: bool,
    pub(super) plan_mode: bool,
    pub(super) inline_selected_idx: usize,
    pub(super) inline_navigated: bool,
    pub(super) active_chat_key: String,
    pub(super) last_synced_draft: String,
    pub(super) cached_slash_key: Option<SlashCacheKey>,
    pub(super) cached_slash_commands: Vec<SlashCommandEntry>,
    pub(super) mention_files: Vec<String>,
    pub(super) mention_project_id: Option<String>,
    pub(super) mention_walked_project_id: Option<String>,
    pub(super) last_observed_project_id: Option<String>,
    pub(super) mention_loading: bool,
    pub(super) mention_task: Option<Task<()>>,
    pub(super) voice_meter_task: Option<Task<()>>,
    carried_editor: Option<Entity<CarriedEditor>>,
    on_edit_citation: Option<EditCitationCallback>,
    _subscriptions: Vec<Subscription>,
}

impl ComposerView {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        pane: WeakEntity<ChatPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_key = slot_chat_key(state.read(cx), slot);
        let initial_pid = slot_project(state.read(cx), slot).map(|project| project.id);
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
            let pid = slot_project(st.read(cx), this.slot).map(|project| project.id);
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
                            this.choose_project(Some(&pid), cx);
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
                && let Some(rid) = slot_repositories(this.state.read(cx), this.slot)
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
            InputEvent::PressEnter { shift, secondary } if !shift => {
                if matches!(
                    this.active_popover,
                    Some(ComposerPopover::Slash | ComposerPopover::Mention)
                ) {
                    this.accept_inline_selection(true, win, cx);
                } else {
                    this.send_or_queue(*secondary, win, cx);
                }
            }
            InputEvent::Focus => {
                this.focused = true;
                let ta_fh = this.textarea.focus_handle(cx);
                let slot_tag = this.slot.tag();
                this.state.update(cx, |s, _| {
                    s.focused_composer_handle = Some((slot_tag, ta_fh))
                });
                this.focus_slot_chat(cx);
                cx.notify();
            }
            InputEvent::Blur => {
                this.focused = false;
                let slot_tag = this.slot.tag();
                this.state.update(cx, |s, _| {
                    if s.focused_composer_handle
                        .as_ref()
                        .is_some_and(|(tag, _)| *tag == slot_tag)
                    {
                        s.focused_composer_handle = None;
                    }
                });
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
            pane,
            focus_handle: cx.focus_handle(),
            menu_focus: cx.focus_handle(),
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
            browsing_harness_id: None,
            model_flyout: ModelFlyout::None,
            flyout_from_hover: false,
            confirm_full_access: false,
            access_change_notice: None,
            project_anchor_hero: false,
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
            voice_meter_task: None,
            carried_editor: None,
            on_edit_citation: None,
            _subscriptions: vec![
                state_sub,
                filter_sub,
                branch_filter_sub,
                new_branch_sub,
                input_sub,
                key_sub,
                cx.on_focus_lost(window, Self::keep_keyboard),
            ],
        }
    }

    pub(crate) fn textarea_focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.textarea.focus_handle(cx)
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    pub(in crate::agent) fn is_focused_and_empty(&self, window: &Window, cx: &gpui::App) -> bool {
        self.textarea.focus_handle(cx).is_focused(window)
            && self.textarea.read(cx).value().is_empty()
    }

    pub(in crate::agent) fn set_on_edit_citation(&mut self, cb: EditCitationCallback) {
        self.on_edit_citation = Some(cb);
    }

    pub(super) fn edit_citation_chip(&self, chip_id: &str, window: &mut Window, cx: &mut App) {
        if let Some(cb) = self.on_edit_citation.as_ref().map(Rc::clone) {
            cb(chip_id.to_owned(), window, cx);
        }
    }

    pub(in crate::agent) fn focus_and_insert_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_slot_chat(cx);
        let cur = self.textarea.read(cx).value().to_string();
        let next = format!("{cur}{text}");
        set_textarea_value_at_end(&self.textarea, next, window, cx);
        self.persist_current_draft(cx);
        let fh = self.textarea.focus_handle(cx);
        window.focus(&fh, cx);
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
            let cur_key = slot_chat_key(self.state.read(cx), self.slot);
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

    pub(crate) fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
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
        self.browsing_harness_id = None;
        self.project_anchor_hero = false;
        self.model_flyout = ModelFlyout::None;
        self.flyout_from_hover = false;
        self.confirm_full_access = false;
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
        cx.notify();
    }

    pub(super) fn dismiss_popover_silent_if_open(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active_popover.is_none() {
            return false;
        }
        self.close_popover_silent(cx);
        true
    }
}
