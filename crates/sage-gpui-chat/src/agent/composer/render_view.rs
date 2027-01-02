//! Render implementation for `ComposerView` (kept separate from stateful handlers to stay <400 lines).

use gpui::{
    Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use gpui_component::input::InputState;

use super::context_popover::chat_context_usage;
use super::dispatch::{can_dispatch_composer, compose_prompt, format_model_parts};
use super::footer::{FooterProps, render_composer_footer};
use super::outdated_banner::{
    outdated_harness_prompt_for, render_access_notice_banner, render_notice,
    render_outdated_harness_banner, render_send_error_banner,
};
use super::pill::render_composer_pill;
use super::pill_props::PillProps;
use super::popover_router::render_active_popover;
use super::popovers::ActivePopoverCtx;
use super::queued::{above_message, opens_from_footer, render_popover_anchor};
use super::target::{primary_git_root, slot_project, slot_repositories};
use super::voice_bar::redraw_while_dictating;
use super::waiting_messages::render_waiting_messages;
use super::{ComposerPopover, ComposerView};
use crate::agent::widgets::conversation_column;
use crate::agent::{ChatSlot, EDITOR_CHAT_WIDTH, resolve_slot_chat_id};
use sage_gpui_core::shell_shared::keybindings::{ToggleDictation, with_keys};
use sage_gpui_core::state::AgentRightPaneMode;
use sage_gpui_core::ui::with_menu_keys;

const SURFACE_RAIL_MAX_PX: f32 = 228.0;

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this_ent = cx.entity();
        let slot_tag = self.slot.tag();
        let chat_key = self.chat_key(cx);
        let dictating = self.is_dictating_slot(cx);
        let s = self.state.read(cx);
        if dictating && !s.has_voice_pre_dictation_draft(&chat_key) {
            let draft = if self.active_chat_key == chat_key {
                self.textarea.read(cx).value().to_string()
            } else {
                s.composer_drafts
                    .get(&chat_key)
                    .cloned()
                    .unwrap_or_default()
            };
            s.capture_voice_pre_dictation_draft(&chat_key, draft);
        }
        self.sync_chat_draft_state(&chat_key, window, cx);
        self.refresh_slash_cache_if_needed(cx);
        redraw_while_dictating(
            &mut self.voice_meter_task,
            dictating,
            Self::is_dictating_slot,
            cx,
        );
        let is_focused = |menu, input: &Entity<InputState>| {
            self.active_popover != Some(menu) && input.focus_handle(cx).is_focused(window)
        };
        let hidden_filter_focused =
            is_focused(ComposerPopover::Project, &self.project_filter_input)
                || is_focused(ComposerPopover::Branch, &self.branch_filter_input)
                || is_focused(ComposerPopover::Branch, &self.new_branch_input)
                || (self.active_popover != Some(ComposerPopover::Carried)
                    && self.is_carried_editor_focused(window, cx));
        let is_left_without_field =
            !dictating && self.active_popover.is_none() && self.focus_handle.is_focused(window);
        if hidden_filter_focused || is_left_without_field {
            let ta = self.textarea.clone();
            window.defer(cx, move |window, cx| {
                ta.update(cx, |inp, cx| inp.focus(window, cx));
            });
        }

        let draft = self.textarea.read(cx).value().to_string();
        let s = self.state.read(cx);
        let vp_w = f32::from(window.viewport_size().width);
        let (sidebar_w, layout_plan) = s.resolve_agent_layout_with_overrides(vp_w, None, None);
        let starts_thread = self.slot == ChatSlot::NewThread;
        let beside_code = self.slot == ChatSlot::Editor;
        let effective_split = s
            .split_chats
            .as_ref()
            .filter(|_| layout_plan.show_split && !starts_thread && !beside_code);
        let split_active = effective_split.is_some();
        let right_w = match layout_plan.right_mode {
            AgentRightPaneMode::Inline { width } => width,
            _ => 0.0,
        };
        let center_w = (vp_w - sidebar_w - right_w).max(320.0);
        let pane_w = if let Some(split) = effective_split {
            let first = f32::from(split.split_percent).clamp(25.0, 75.0) / 100.0;
            let is_first = self.slot == ChatSlot::Primary;
            center_w * if is_first { first } else { 1.0 - first }
        } else if beside_code {
            EDITOR_CHAT_WIDTH
        } else if starts_thread {
            vp_w - SURFACE_RAIL_MAX_PX
        } else {
            center_w
        };
        let narrow = pane_w < 700.0;

        let palette = s.palette();
        let chat_id = resolve_slot_chat_id(s, self.slot);
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let active_turn = s.is_chat_busy(&chat_key);
        let attachments = s.attachments_for(&chat_key).to_vec();
        let chips = s.context_chips_for(&chat_key).to_vec();
        let nothing_to_list = match self.active_popover {
            Some(ComposerPopover::Citations) => !chips.iter().any(|c| c.citation.is_some()),
            Some(ComposerPopover::Carried) => !chips.iter().any(|c| c.is_carried()),
            _ => false,
        };
        if nothing_to_list {
            self.active_popover = None;
        }
        let sel = s.selection_for_chat(&chat_key);
        let cur_h = sel
            .harness_id
            .as_deref()
            .and_then(|hid| s.harnesses.iter().find(|h| h.id == hid))
            .or_else(|| s.selected_harness());
        let models = cur_h.map_or(&[][..], |h| s.cached_models_for_harness(&h.id));
        let (sel_model, sel_effort) = (sel.model_id.clone(), sel.effort.as_deref());
        let access_mode = s.effective_access_mode_for(&chat_key, false);
        let access_label = s.effective_access_label_for(&chat_key, self.plan_mode);
        let project = slot_project(s, self.slot);
        let repositories = slot_repositories(s, self.slot);
        let branch_name = project
            .as_ref()
            .and_then(|_| primary_git_root(&repositories)?.branch.clone());
        let usage = chat_context_usage(s, &chat_key);
        let has_images = attachments.iter().any(|a| a.image_bytes.is_some());
        let composed = compose_prompt(draft.trim(), &attachments, &chips);
        let (vm, send_ok) =
            can_dispatch_composer(s, &chat_key, loaded, (draft.trim(), &composed), has_images);
        let has_content = !composed.trim().is_empty() || has_images;
        let busy_send_name = (active_turn && has_content)
            .then(|| self.busy_send_name(s, &chat_key, draft.trim(), &composed, cx));
        let h_name = cur_h.map_or("Harness", |h| h.name.as_str());
        let (model_name, effort_label) =
            format_model_parts(models, sel_model.as_deref(), sel_effort);
        let chosen_hid = cur_h.map(|h| h.id.as_str());
        let shown_hid = self.browsing_harness_id.as_deref().or(chosen_hid);
        let is_chosen = shown_hid == chosen_hid;
        let ctx = ActivePopoverCtx {
            view: self,
            state: s,
            app: cx,
            draft: &draft,
            chat_key: &chat_key,
            slot_tag,
            narrow,
            harness: cur_h,
            harness_name: h_name,
            access_mode,
            access_label: &access_label,
            shown_harness_id: shown_hid,
            is_chosen_harness: is_chosen,
            selected_model_id: sel_model.as_deref().filter(|_| is_chosen),
            selected_effort: sel_effort.filter(|_| is_chosen),
            usage: &usage,
            project: project.as_ref(),
            repositories: &repositories,
            chips: &chips,
        };
        let pop_kind = self.active_popover;
        let popover_el = pop_kind
            .filter(|kind| *kind != ComposerPopover::Project || !self.project_anchor_hero)
            .map(|kind| render_active_popover(kind, &ctx, &palette, &this_ent));
        let pill = render_composer_pill(
            &PillProps {
                view: self,
                workbench: s,
                chat_key: &chat_key,
                narrow,
                active_turn,
                dictating,
                dictate_label: with_keys("Dictate", &ToggleDictation, cx),
                draft_text: &draft,
                has_content,
                busy_send_name,
                send_ok,
                disabled_reason: vm.disabled_reason,
                harness_status: (!matches!(
                    vm.harness_status.as_str(),
                    "Ready" | "Test simulator" | "Idle" | "Live" | "Closed"
                ))
                .then_some(vm.harness_status),
                harness: cur_h,
                model_name,
                effort_label,
                context_pct: usage.pct(),
                attachments: &attachments,
                chips: &chips,
            },
            &this_ent,
            &palette,
        );
        let footer = render_composer_footer(
            &FooterProps {
                view: self,
                narrow,
                split_active,
                project: project.as_ref(),
                branch_name: branch_name.as_deref(),
                access_mode: s.effective_access_mode_for(&chat_key, self.plan_mode),
                access_label: &access_label,
                is_access_known: sel.access_mode.is_some()
                    || s.is_host_connected(&s.host_id_for_chat(&chat_key)),
                active_turn,
            },
            &this_ent,
            &palette,
            cx,
        );

        let from_footer = opens_from_footer(pop_kind);
        let edge = above_message(if from_footer { 4.0 } else { 6.0 });
        let keeps_typing = matches!(
            pop_kind,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        );
        let edge = if keeps_typing {
            edge
        } else {
            with_menu_keys(edge, &self.menu_focus)
        };
        let outdated_prompt = cur_h.and_then(outdated_harness_prompt_for);
        let send_error =
            render_send_error_banner(s, cur_h, &chat_key, slot_tag, &self.state, &palette);
        let access_notice = self
            .access_change_notice
            .clone()
            .filter(|notice| s.is_access_stepped_down(&chat_key, self.plan_mode, notice));
        let waiting = render_waiting_messages(s, &self.state, &chat_key, slot_tag, &palette);
        let notices = s.composer_notices(&chat_key, starts_thread);

        let popover_el = popover_el
            .map(|pop| render_popover_anchor(slot_tag, pop_kind, edge, narrow, pop, &this_ent, cx));
        let (pill_pop, footer_pop) = if from_footer {
            (None, popover_el)
        } else {
            (popover_el, None)
        };

        conversation_column()
            .when(starts_thread, |col| col.max_w(px(728.0)))
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .debug_selector(move || format!("composer-{slot_tag}"))
            .relative()
            .pt(px(6.0))
            .pb(px(10.0))
            .on_action(cx.listener(|this, _: &ToggleDictation, win, cx| {
                this.start_voice_dictation(win, cx);
            }))
            .on_action(cx.listener(Self::on_dismiss))
            .when_some(outdated_prompt, |col, prompt| {
                col.child(render_outdated_harness_banner(
                    &prompt,
                    slot_tag,
                    &self.state,
                    &palette,
                ))
            })
            .children(send_error)
            .children(notices.into_iter().map(|message| {
                render_notice(message, &palette).debug_selector(|| "composer-notice".to_owned())
            }))
            .when_some(access_notice, |col, msg| {
                col.child(render_access_notice_banner(
                    msg, slot_tag, &this_ent, &palette,
                ))
            })
            .children(waiting)
            .child(div().relative().w_full().child(pill).children(pill_pop))
            .child(div().relative().w_full().child(footer).children(footer_pop))
    }
}
