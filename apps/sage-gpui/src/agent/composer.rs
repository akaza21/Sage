//! Agent Mode Composer dock (`ref_01_agent_home.png`): 0ms cached async model picker,
//! inline top location strip, integrated access pill & circular context ring, and popovers.

mod attachments;
mod context_popover;
mod dispatch;
mod inline_popovers;
mod model_menu;
mod pill;
mod popovers;
mod queued;

use gpui::{
    Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Styled, Subscription, Task, Window, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::v_flex;
use sage_domain::project::WorkspaceEntry;

use self::attachments::prompt_and_load_attachment;
use self::dispatch::{
    ActivePopoverCtx, can_dispatch_composer, compose_prompt, compute_context_usage,
    execute_send_or_queue, execute_slash_action, extract_mention_query, format_model_label,
    render_active_popover, resolve_active_slash_commands,
};
use self::inline_popovers::{SlashAction, spawn_mention_walk};
use self::pill::{PillProps, render_composer_pill};
use self::queued::{
    render_popover_anchor, render_queue_hint, render_queued_drawer, replace_mention_in_draft,
    resolve_location_labels, set_textarea_value_at_end,
};
use super::{ChatSlot, brand_color, resolve_slot_chat_id};
use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerPopover {
    Plus,
    Model,
    Context,
    Access,
    Slash,
    Mention,
}

pub(super) struct ComposerView {
    state: Entity<WorkbenchState>,
    slot: ChatSlot,
    focus_handle: FocusHandle,
    textarea: Entity<TextareaState>,
    model_filter_input: Entity<InputState>,
    active_popover: Option<ComposerPopover>,
    dismissed_popover: Option<ComposerPopover>,
    pub(super) starred_only: bool,
    pub(super) confirm_full_access: bool,
    focused: bool,
    plan_mode: bool,
    next_attach_id: u64,
    mention_files: Vec<WorkspaceEntry>,
    mention_project_id: Option<String>,
    mention_loading: bool,
    mention_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ComposerView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Ask anything, @ to mention, / for commands")
        });
        let model_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter models…"));
        let state_sub = cx.observe(&state, |this, st, cx| {
            let pid = st.read(cx).active_project.as_ref().map(|p| p.id.clone());
            if this.mention_project_id != pid {
                this.mention_files.clear();
                this.mention_project_id = None;
                this.mention_loading = false;
                this.mention_task = None;
            }
            cx.notify();
        });
        let filter_sub = cx.subscribe_in(&model_filter_input, window, |_, _, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let input_sub = cx.subscribe_in(&textarea, window, |this, _, ev, win, cx| match ev {
            InputEvent::Change => this.sync_inline_popovers(cx),
            InputEvent::PressEnter { shift, .. } if !shift => this.send_or_queue(win, cx),
            InputEvent::Focus => {
                this.focused = true;
                cx.notify();
            }
            InputEvent::Blur => {
                this.focused = false;
                cx.notify();
            }
            _ => {}
        });
        Self {
            state,
            slot,
            focus_handle: cx.focus_handle(),
            textarea,
            model_filter_input,
            active_popover: None,
            dismissed_popover: None,
            starred_only: false,
            confirm_full_access: false,
            focused: false,
            plan_mode: false,
            next_attach_id: 1,
            mention_files: Vec::new(),
            mention_project_id: None,
            mention_loading: false,
            mention_task: None,
            _subscriptions: vec![state_sub, filter_sub, input_sub],
        }
    }

    pub(super) fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        set_textarea_value_at_end(&self.textarea, text.to_owned(), window, cx);
        self.close_popover(window, cx);
    }

    pub(super) fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover_silent(cx);
        let fh = self.textarea.focus_handle(cx);
        window.focus(&fh, cx);
    }

    pub(super) fn close_popover_silent(&mut self, cx: &mut Context<Self>) {
        self.active_popover = None;
        self.confirm_full_access = false;
        cx.notify();
    }

    pub(super) fn dismiss_popover_outside(&mut self, button: MouseButton, cx: &mut Context<Self>) {
        if let Some(prev) = self.active_popover.take() {
            self.confirm_full_access = false;
            self.dismissed_popover = (button == MouseButton::Left).then_some(prev);
            cx.notify();
        }
    }

    pub(super) fn toggle_popover(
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
        self.dismissed_popover = None;
        self.confirm_full_access = false;
        self.active_popover = if self.active_popover == Some(target) {
            let fh = self.textarea.focus_handle(cx);
            window.focus(&fh, cx);
            None
        } else {
            if target == ComposerPopover::Model {
                self.state
                    .update(cx, |s, cx| s.ensure_selected_models_cached(cx));
                let fh = self.model_filter_input.focus_handle(cx);
                window.focus(&fh, cx);
            } else {
                window.focus(&self.focus_handle, cx);
            }
            Some(target)
        };
        cx.notify();
    }

    pub(super) fn toggle_plan_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_mode = !self.plan_mode;
        self.close_popover(window, cx);
    }

    pub(super) fn pick_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover(window, cx);
        let chat_key = resolve_slot_chat_id(self.state.read(cx), self.slot)
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let attach_id = format!("att-{}", self.next_attach_id);
        self.next_attach_id += 1;
        prompt_and_load_attachment(self.state.clone(), chat_key, attach_id, cx);
    }

    fn apply_slash(&mut self, action: SlashAction, win: &mut Window, cx: &mut Context<Self>) {
        execute_slash_action(&self.state, self.slot, &mut self.plan_mode, action, cx);
        self.textarea.update(cx, |ta, cx| ta.set_value("", win, cx));
        self.close_popover(win, cx);
    }

    pub(super) fn insert_mention(
        &mut self,
        rel_path: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = replace_mention_in_draft(&self.textarea.read(cx).value(), rel_path);
        set_textarea_value_at_end(&self.textarea, next, win, cx);
        self.close_popover(win, cx);
    }

    pub(super) fn send_or_queue(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let raw = self.textarea.read(cx).value().trim().to_owned();
        if execute_send_or_queue(&self.state, self.slot, &raw, self.plan_mode, cx) {
            self.textarea.update(cx, |ta, cx| ta.set_value("", win, cx));
            self.close_popover(win, cx);
        }
    }

    pub(super) fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if let Some(cid) = resolve_slot_chat_id(s, self.slot) {
                s.cancel_turn_for_chat(&cid, cx);
            }
        });
    }

    fn sync_inline_popovers(&mut self, cx: &mut Context<Self>) {
        let text = self.textarea.read(cx).value().to_string();
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            self.active_popover = Some(ComposerPopover::Slash);
        } else if extract_mention_query(&text).is_some() {
            self.active_popover = Some(ComposerPopover::Mention);
            self.mention_task = spawn_mention_walk(
                &self.state,
                &mut self.mention_project_id,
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
            self.mention_loading = false;
            self.mention_task = None;
            cx.notify();
        }
    }
}

impl Render for ComposerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this_ent = cx.entity();
        let slot_tag = self.slot.tag();
        let draft = self.textarea.read(cx).value().to_string();
        let model_filter = self.model_filter_input.read(cx).value().to_string();
        let s = self.state.read(cx);
        let palette = SagePalette::for_ui_theme(s.theme);
        let chat_id = resolve_slot_chat_id(s, self.slot);
        let chat_key = chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY).to_owned();
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let is_draft = loaded.is_none_or(|l| l.view.turns.is_empty());
        let active_turn = loaded.is_some_and(|l| l.view.cancellable_turn_id.is_some());
        let queued = chat_id
            .as_deref()
            .map_or_else(Vec::new, |id| s.queued_prompts_for(id).to_vec());
        let attachments = s.attachments_for(&chat_key).to_vec();
        let chips = s.context_chips_for(&chat_key).to_vec();
        let cur_h = s.selected_harness().cloned();
        let models = cur_h
            .as_ref()
            .map_or(&[][..], |h| s.cached_models_for_harness(&h.id));
        let (sel_model, sel_effort) = (s.selected_model_id.clone(), s.selected_effort.as_deref());
        let (access_mode, access_label) =
            (s.effective_access_mode(false), s.effective_access_label());
        let access_modes = cur_h
            .as_ref()
            .map_or(&[][..], |h| h.access_modes.as_slice());
        let (project_name, branch_name) = resolve_location_labels(s);
        let acp_commands = if self.active_popover == Some(ComposerPopover::Slash) {
            resolve_active_slash_commands(s, loaded)
        } else {
            Vec::new()
        };
        let usage = compute_context_usage(loaded, &attachments, &chips);
        let composed = compose_prompt(draft.trim(), &attachments, &chips);
        let (_, send_ok) = can_dispatch_composer(s, loaded, &composed);
        let h_name = cur_h.as_ref().map_or("Harness", |h| h.name.as_str());
        let h_brand = cur_h.as_ref().and_then(|h| h.brand);
        let h_dot = brand_color(h_brand, &palette);
        let m_label = format_model_label(models, sel_model.as_deref(), sel_effort);

        let popover_el = self.active_popover.map(|kind| {
            render_active_popover(
                &ActivePopoverCtx {
                    kind,
                    draft: &draft,
                    slot_tag,
                    harness_name: h_name,
                    harness_brand: h_brand,
                    harness_dot: h_dot,
                    access_mode,
                    access_label: &access_label,
                    access_modes,
                    confirm_full_access: self.confirm_full_access,
                    plan_mode: self.plan_mode,
                    harnesses: &s.harnesses,
                    selected_harness_id: cur_h.as_ref().map(|h| h.id.as_str()),
                    models,
                    selected_model_id: sel_model.as_deref(),
                    selected_effort: sel_effort,
                    starred_models: &s.starred_models,
                    model_filter: &model_filter,
                    starred_only: self.starred_only,
                    acp_commands: &acp_commands,
                    mention_files: &self.mention_files,
                    mention_loading: self.mention_loading,
                    usage: &usage,
                },
                &self.model_filter_input,
                &palette,
                &self.state,
                &this_ent,
            )
        });
        let pill = render_composer_pill(
            &PillProps {
                slot_tag,
                chat_key: &chat_key,
                is_draft,
                project_name: &project_name,
                branch_name: branch_name.as_deref(),
                active_popover: self.active_popover,
                focused: self.focused,
                plan_mode: self.plan_mode,
                active_turn,
                has_content: !composed.trim().is_empty(),
                send_ok,
                harness_brand: h_brand,
                harness_dot: h_dot,
                model_label: m_label,
                access_mode,
                access_label: &access_label,
                context_pct: usage.pct(),
                attachments: &attachments,
                chips: &chips,
            },
            &self.textarea,
            &self.state,
            &this_ent,
            &palette,
        );

        let pop_kind = self.active_popover;
        let pop_bottom = if is_draft { 154.0 } else { 122.0 };
        v_flex()
            .track_focus(&self.focus_handle)
            .relative()
            .w_full()
            .max_w(px(768.0))
            .mx_auto()
            .px(px(20.0))
            .pt(px(4.0))
            .pb(px(14.0))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|t, _, _, _| t.dismissed_popover = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|t, _, _, _| t.dismissed_popover = None),
            )
            .on_action(
                cx.listener(|this, _: &crate::shell::DismissOverlay, win, cx| {
                    if this.active_popover.is_some() {
                        this.close_popover(win, cx);
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .when(!queued.is_empty(), |d| {
                d.child(render_queued_drawer(
                    &queued,
                    chat_id.as_deref(),
                    slot_tag,
                    &self.state,
                    &palette,
                ))
            })
            .child(pill)
            .when(active_turn, |d| d.child(render_queue_hint(&palette)))
            .when_some(popover_el, |d, pop| {
                d.child(render_popover_anchor(
                    slot_tag, pop_kind, pop_bottom, pop, &this_ent,
                ))
            })
    }
}
