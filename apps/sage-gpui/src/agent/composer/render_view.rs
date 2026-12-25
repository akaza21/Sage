//! Render implementation for `ComposerView` (kept separate from stateful handlers to stay <400 lines).

use gpui::{
    Context, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use super::context_popover::compute_context_usage;
use super::dispatch::{can_dispatch_composer, compose_prompt, format_model_parts};
use super::footer::{FooterProps, render_composer_footer};
use super::model_menu::most_model_rows;
use super::outdated_banner::{
    outdated_harness_prompt_for, render_access_notice_banner, render_notice,
    render_outdated_harness_banner, render_send_error_banner,
};
use super::pill::{PillProps, render_composer_pill};
use super::popover_router::{ActivePopoverCtx, render_active_popover};
use super::queued::{above_message, footer_menu_edge, opens_from_footer, render_popover_anchor};
use super::target::{slot_project, slot_repositories};
use super::voice_bar::sync_voice_meter_timer;
use super::waiting_messages::render_waiting_messages;
use super::{ComposerPopover, ComposerView};
use crate::agent::widgets::conversation_column;
use crate::agent::{ChatSlot, EDITOR_CHAT_WIDTH, brand_color, resolve_slot_chat_id, slot_chat_key};
use crate::settings::{HarnessCardState, classify_harness_readiness};
use crate::shell::{ToggleDictation, with_keys};

const SURFACE_RAIL_MAX_PX: f32 = 228.0;

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this_ent = cx.entity();
        let slot_tag = self.slot.tag();
        let chat_key_now = slot_chat_key(self.state.read(cx), self.slot);
        let dictating_now = self.state.read(cx).voice_state.dictating_chat_id.as_deref()
            == Some(chat_key_now.as_str());
        if dictating_now
            && !self
                .state
                .read(cx)
                .has_voice_pre_dictation_draft(&chat_key_now)
        {
            let pre = if self.active_chat_key == chat_key_now {
                self.textarea.read(cx).value().to_string()
            } else {
                self.state
                    .read(cx)
                    .composer_drafts
                    .get(&chat_key_now)
                    .cloned()
                    .unwrap_or_default()
            };
            self.state
                .read(cx)
                .capture_voice_pre_dictation_draft(&chat_key_now, pre);
        }
        self.sync_chat_draft_state(&chat_key_now, window, cx);
        self.refresh_slash_cache_if_needed(cx);
        sync_voice_meter_timer(self, dictating_now, cx);
        let hidden_filter_focused = (self.active_popover != Some(ComposerPopover::Project)
            && self
                .project_filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window))
            || (self.active_popover != Some(ComposerPopover::Branch)
                && (self
                    .branch_filter_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    || self
                        .new_branch_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)))
            || (self.active_popover != Some(ComposerPopover::Carried)
                && self.is_carried_editor_focused(window, cx));
        let is_left_without_field =
            !dictating_now && self.active_popover.is_none() && self.focus_handle.is_focused(window);
        if hidden_filter_focused || is_left_without_field {
            let ta = self.textarea.clone();
            window.defer(cx, move |window, cx| {
                ta.update(cx, |inp, cx| inp.focus(window, cx));
            });
        }

        let draft = self.textarea.read(cx).value().to_string();
        let project_filter = self.project_filter_input.read(cx).value().to_string();
        let branch_filter = self.branch_filter_input.read(cx).value().to_string();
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
            crate::state::AgentRightPaneMode::Inline { width } => width,
            _ => 0.0,
        };
        let center_w = (vp_w - sidebar_w - right_w).max(320.0);
        let pane_w = if let Some(split) = effective_split {
            let pct = f32::from(split.split_percent).clamp(25.0, 75.0) / 100.0;
            if self.slot == ChatSlot::Primary {
                center_w * pct
            } else {
                center_w * (1.0 - pct)
            }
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
        let chat_key = slot_chat_key(s, self.slot);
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
            .or_else(|| s.selected_harness())
            .cloned();
        let models = cur_h
            .as_ref()
            .map_or(&[][..], |h| s.cached_models_for_harness(&h.id));
        let (sel_model, sel_effort) = (sel.model_id.clone(), sel.effort.as_deref());
        let access_mode = s.effective_access_mode_for(&chat_key, false);
        let access_label = s.effective_access_label_for(&chat_key, self.plan_mode);
        let access_modes = cur_h
            .as_ref()
            .map_or(&[][..], |h| h.access_modes.as_slice());
        let project = slot_project(s, self.slot);
        let repositories = slot_repositories(s, self.slot);
        let branch_name = project
            .as_ref()
            .and_then(|_| repositories.roots.first()?.branch.clone());
        let device_name = s.local_device_name().to_owned();
        let chat_prs = chat_id
            .as_deref()
            .and_then(|cid| s.chat_pull_requests.get(cid))
            .map_or(&[][..], Vec::as_slice);
        let model_window =
            sage_domain::harness::ModelOption::launched(models, sel_model.as_deref())
                .and_then(|m| m.context_window);
        let usage = compute_context_usage(loaded, &attachments, &chips, model_window);
        let has_images = attachments.iter().any(|a| a.image_bytes.is_some());
        let composed = compose_prompt(draft.trim(), &attachments, &chips);
        let (vm, send_ok) = can_dispatch_composer(s, &chat_key, loaded, &composed, has_images);
        let h_name = cur_h.as_ref().map_or("Harness", |h| h.name.as_str());
        let h_brand = cur_h.as_ref().and_then(|h| h.brand);
        let h_dot = brand_color(h_brand, &palette);
        let (model_name, effort_label) =
            format_model_parts(models, sel_model.as_deref(), sel_effort);
        let dictating = s.voice_state.dictating_chat_id.as_deref() == Some(chat_key.as_str());
        let voice_metrics = if dictating {
            s.voice_live_metrics()
        } else {
            Default::default()
        };
        let (voice_partial, voice_stable_partial, voice_unstable_tail) = if dictating {
            (
                s.voice_state.partial_text.as_str(),
                s.voice_state.stable_partial_text.as_str(),
                s.voice_state.unstable_tail_text.as_str(),
            )
        } else {
            ("", "", "")
        };

        let popover_el = self.active_popover.map(|kind| {
            let browse_hid = self
                .browsing_harness_id
                .as_deref()
                .or_else(|| cur_h.as_ref().map(|h| h.id.as_str()));
            let browse_models = browse_hid.map_or(&[][..], |id| s.cached_models_for_harness(id));
            let browsing_other = browse_hid != cur_h.as_ref().map(|h| h.id.as_str());
            render_active_popover(
                &ActivePopoverCtx {
                    kind,
                    draft: &draft,
                    chat_key: &chat_key,
                    slot_tag,
                    narrow,
                    harness_name: h_name,
                    harness_brand: h_brand,
                    harness_dot: h_dot,
                    access_mode,
                    access_label: &access_label,
                    access_modes,
                    confirm_full_access: self.confirm_full_access,
                    plan_mode: self.plan_mode,
                    harnesses: &s.harnesses,
                    disabled_harnesses: &s.disabled_harnesses,
                    selected_harness_id: browse_hid,
                    models: browse_models,
                    most_model_rows: most_model_rows(s, browse_hid),
                    is_chosen_harness: !browsing_other,
                    models_loading: browse_hid
                        .is_some_and(|id| s.models_fetch_tasks.contains_key(id)),
                    selected_model_id: if browsing_other {
                        None
                    } else {
                        sel_model.as_deref()
                    },
                    selected_effort: if browsing_other { None } else { sel_effort },
                    starred_models: &s.starred_models,
                    model_flyout: self.model_flyout,
                    flyout_from_hover: self.flyout_from_hover,
                    slash_commands: &self.cached_slash_commands,
                    slash_scroll: &self.slash_scroll,
                    mention_files: &self.mention_files,
                    mention_loading: self.mention_loading,
                    inline_selected_idx: self.inline_selected_idx,
                    usage: &usage,
                    device_prefs: &s.device_prefs,
                    projects: &s.projects,
                    active_project: s
                        .active_project
                        .as_ref()
                        .filter(|p| project.as_ref().is_some_and(|slot| slot.id == p.id)),
                    active_project_id: project.as_ref().map(|p| p.id.as_str()),
                    is_projectless: project.is_none(),
                    project_filter: &project_filter,
                    branch_filter: &branch_filter,
                    branch_list: self.branch_list.as_ref(),
                    branch_loading: self.branch_loading,
                    creating_branch: self.creating_branch,
                    repositories: &repositories,
                    chat_prs,
                    chips: &chips,
                    carried_editor: self.carried_editor.as_ref(),
                },
                &self.project_filter_input,
                &self.branch_filter_input,
                &self.new_branch_input,
                &palette,
                &self.state,
                &this_ent,
            )
        });
        let pill = render_composer_pill(
            &PillProps {
                slot_tag,
                chat_key: &chat_key,
                narrow,
                active_popover: self.active_popover,
                focused: self.focused,
                plan_mode: self.plan_mode,
                active_turn,
                dictating,
                dictate_label: with_keys("Dictate", &ToggleDictation, cx),
                voice_metrics,
                draft_text: &draft,
                voice_partial_text: voice_partial,
                voice_stable_partial_text: voice_stable_partial,
                voice_unstable_tail_text: voice_unstable_tail,
                has_content: !composed.trim().is_empty() || has_images,
                send_ok,
                disabled_reason: vm.disabled_reason,
                harness_status: (!matches!(
                    vm.harness_status.as_str(),
                    "Ready" | "Test simulator" | "Idle" | "Live" | "Closed"
                ))
                .then_some(vm.harness_status),
                harness_name: h_name,
                harness_id: cur_h
                    .as_ref()
                    .and_then(|h| h.binding_id.as_deref().or(Some(h.id.as_str()))),
                harness_brand: h_brand,
                harness_dot: h_dot,
                model_name,
                effort_label,
                context_pct: usage.pct(),
                attachments: &attachments,
                chips: &chips,
                workbench: s,
                carried_load: s.carried_load().filter(|_| starts_thread),
            },
            &self.textarea,
            &self.state,
            &this_ent,
            &palette,
        );
        let footer = render_composer_footer(
            &FooterProps {
                slot_tag,
                narrow,
                split_active,
                device_name: &device_name,
                has_project: project.is_some(),
                project_name: project
                    .as_ref()
                    .map_or("Choose project", |p| p.name.as_str()),
                branch_name: branch_name.as_deref(),
                access_mode: s.effective_access_mode_for(&chat_key, self.plan_mode),
                access_label: &access_label,
                active_turn,
                active_popover: self.active_popover,
            },
            &this_ent,
            &palette,
        );

        let pop_kind = self.active_popover;
        let popover_el = popover_el
            .filter(|_| pop_kind != Some(ComposerPopover::Project) || !self.project_anchor_hero);
        let edge = footer_menu_edge(pop_kind, self.slot, s, window);
        let (pill_pop, footer_pop) = if opens_from_footer(pop_kind) {
            (None, popover_el)
        } else {
            (popover_el, None)
        };
        let outdated_prompt = cur_h.as_ref().and_then(outdated_harness_prompt_for);
        let needs_sign_in = cur_h.as_ref().is_some_and(|harness| {
            classify_harness_readiness(harness) == HarnessCardState::NeedsSignIn
        });
        let send_error = s.last_send_errors.get(&chat_key).cloned();
        let access_notice = self
            .access_change_notice
            .clone()
            .filter(|notice| s.is_access_stepped_down(&chat_key, self.plan_mode, notice));
        let waiting = render_waiting_messages(s, &self.state, &chat_key, slot_tag, &palette);
        let notices = s.composer_notices(&chat_key, starts_thread);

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
            .when_some(send_error, |col, err| {
                col.child(render_send_error_banner(
                    err,
                    needs_sign_in,
                    chat_key.clone(),
                    slot_tag,
                    &self.state,
                    &palette,
                ))
            })
            .children(notices.into_iter().map(|message| {
                render_notice(message, &palette).debug_selector(|| "composer-notice".to_owned())
            }))
            .when_some(access_notice, |col, msg| {
                col.child(render_access_notice_banner(
                    msg, slot_tag, &this_ent, &palette,
                ))
            })
            .children(waiting)
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(pill)
                    .when_some(pill_pop, |d, pop| {
                        d.child(render_popover_anchor(
                            slot_tag,
                            pop_kind,
                            above_message(6.0),
                            narrow,
                            pop,
                            &this_ent,
                            cx,
                        ))
                    }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(footer)
                    .when_some(footer_pop, |d, pop| {
                        d.child(render_popover_anchor(
                            slot_tag, pop_kind, edge, narrow, pop, &this_ent, cx,
                        ))
                    }),
            )
    }
}
