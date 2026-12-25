//! Active composer popover router keeping `dispatch.rs` focused on availability and send logic.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, IntoElement, ParentElement, ScrollHandle,
    Styled, Window, div,
};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::LocalBranchList;
use sage_workbench_store::{DevicePreferences, PullRequestRecord};

use super::branch_menu::{BranchPopoverProps, render_branch_popover};
use super::carried_summary::CarriedEditor;
use super::citation_popover::render_citations_popover;
use super::context_popover::{ContextUsage, render_context_popover};
use super::dispatch::extract_mention_query;
use super::inline_popovers::{MentionPopoverProps, render_mention_popover, render_slash_popover};
use super::location_menus::render_device_popover;
use super::model_menu::{ModelMenuProps, render_model_popover};
use super::popovers::{
    AccessPopoverProps, PlusMenuProps, render_access_popover, render_plus_popover,
};
use super::project_menu::{ProjectPopoverProps, render_project_popover};
use super::queued::composer_popover_id;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::slot_chat_key;
use crate::popover::PopoverDismissRegistry;
use crate::runtime::SlashCommandEntry;
use crate::state::{ComposerContextChip, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn opens(
    composer: &Entity<ComposerView>,
    menu: ComposerPopover,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let composer = composer.clone();
    move |_, window, cx| composer.update(cx, |this, cx| this.toggle_popover(menu, window, cx))
}

impl ComposerView {
    pub(super) fn keep_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = window.focus_lost_restore_target(cx)
            && [&self.menu_focus, &self.focus_handle].contains(&&place)
        {
            window.focus(&place, cx);
        }
    }

    pub(in crate::agent) fn is_hero_project_popover_open(&self) -> bool {
        self.active_popover == Some(ComposerPopover::Project) && self.project_anchor_hero
    }

    pub(crate) fn toggle_project_popover_from_hero(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = composer_popover_id(self.slot.tag(), ComposerPopover::Project, true);
        if !PopoverDismissRegistry::should_open_on_toggle(
            &id,
            self.is_hero_project_popover_open(),
            window,
            cx,
        ) {
            self.close_popover(window, cx);
            return;
        }
        self.focus_slot_chat(cx);
        self.browsing_harness_id = None;
        self.model_flyout = ModelFlyout::None;
        self.confirm_full_access = false;
        self.project_anchor_hero = true;
        self.project_filter_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
            inp.focus(window, cx);
        });
        self.active_popover = Some(ComposerPopover::Project);
        cx.notify();
    }

    pub(super) fn dismiss_access_change_notice(&mut self, cx: &mut Context<Self>) {
        if self.access_change_notice.take().is_some() {
            cx.notify();
        }
    }

    /// N-002: browsing harness tabs inside the model picker previews that harness's models
    /// without mutating the chat's selected harness or access mode until a model is picked.
    pub(super) fn preview_harness_tab(&mut self, harness_id: String, cx: &mut Context<Self>) {
        self.browsing_harness_id = Some(harness_id.clone());
        self.state.update(cx, |s, cx| {
            if s.cached_models_for_harness(&harness_id).is_empty() {
                s.request_harness_models_async(harness_id, cx);
            }
        });
        self.set_model_flyout(ModelFlyout::None, false, cx);
        cx.notify();
    }

    pub(super) fn commit_model_selection(
        &mut self,
        chat_key: &str,
        model_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_browsed_harness(chat_key, cx);
        self.state
            .update(cx, |s, cx| s.select_model_for_chat(chat_key, model_id, cx));
        self.close_popover(window, cx);
    }

    pub(super) fn commit_effort_selection(
        &mut self,
        chat_key: &str,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.commit_browsed_harness(chat_key, cx);
        self.state
            .update(cx, |s, cx| s.select_effort_for_chat(chat_key, effort, cx));
        self.set_model_flyout(ModelFlyout::None, false, cx);
    }

    pub(super) fn commit_browsed_harness(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        if let Some(target_hid) = self.browsing_harness_id.take() {
            let current_hid = self
                .state
                .read(cx)
                .harness_for_chat(chat_key)
                .map(|h| h.id.clone());
            if current_hid.as_deref() != Some(target_hid.as_str()) {
                let notice = self.state.update(cx, |s, cx| {
                    s.select_harness_for_chat_with_notice(chat_key, target_hid, cx)
                });
                self.access_change_notice = notice;
            }
        }
    }

    pub(in crate::agent) fn toggle_popover(
        &mut self,
        target: ComposerPopover,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = composer_popover_id(self.slot.tag(), target, false);
        let currently_open = self.active_popover == Some(target) && !self.project_anchor_hero;
        if !PopoverDismissRegistry::should_open_on_toggle(&id, currently_open, window, cx) {
            self.close_popover(window, cx);
            return;
        }
        self.focus_slot_chat(cx);
        self.browsing_harness_id = None;
        self.model_flyout = ModelFlyout::None;
        self.confirm_full_access = false;
        self.project_anchor_hero = false;
        if target == ComposerPopover::Model {
            let ckey = slot_chat_key(self.state.read(cx), self.slot);
            self.state.update(cx, |s, cx| {
                if let Some(hid) = s.harness_for_chat(&ckey).map(|h| h.id.clone()) {
                    if s.cached_models_for_harness(&hid).is_empty() {
                        s.request_harness_models_async(hid, cx);
                    }
                } else {
                    s.ensure_selected_models_cached(cx);
                }
            });
            window.focus(&self.menu_focus, cx);
        } else if target == ComposerPopover::Project {
            self.project_filter_input.update(cx, |inp, cx| {
                inp.set_value("", window, cx);
                inp.focus(window, cx);
            });
        } else if target == ComposerPopover::Branch {
            self.open_branch_popover(window, cx);
        } else {
            window.focus(&self.menu_focus, cx);
        }
        self.active_popover = Some(target);
        cx.notify();
    }
}

pub(super) struct ActivePopoverCtx<'a> {
    pub kind: ComposerPopover,
    pub draft: &'a str,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub harness_name: &'a str,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub access_modes: &'a [AccessModeCapability],
    pub confirm_full_access: bool,
    pub plan_mode: bool,
    pub harnesses: &'a [HarnessDefinition],
    pub disabled_harnesses: &'a [String],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub most_model_rows: usize,
    pub is_chosen_harness: bool,
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub model_flyout: ModelFlyout,
    pub flyout_from_hover: bool,
    pub slash_commands: &'a [SlashCommandEntry],
    pub slash_scroll: &'a ScrollHandle,
    pub mention_files: &'a [String],
    pub mention_loading: bool,
    pub inline_selected_idx: usize,
    pub usage: &'a ContextUsage,
    pub device_prefs: &'a DevicePreferences,
    pub projects: &'a [ProjectListItem],
    pub active_project: Option<&'a ProjectSummary>,
    pub active_project_id: Option<&'a str>,
    pub is_projectless: bool,
    pub project_filter: &'a str,
    pub branch_filter: &'a str,
    pub branch_list: Option<&'a LocalBranchList>,
    pub branch_loading: bool,
    pub creating_branch: bool,
    pub repositories: &'a ProjectRepositoryStatus,
    pub chat_prs: &'a [PullRequestRecord],
    pub chips: &'a [ComposerContextChip],
    pub carried_editor: Option<&'a Entity<CarriedEditor>>,
}

pub(super) fn render_active_popover(
    ctx: &ActivePopoverCtx<'_>,
    project_filter_input: &Entity<InputState>,
    branch_filter_input: &Entity<InputState>,
    new_branch_input: &Entity<InputState>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    match ctx.kind {
        ComposerPopover::Plus => render_plus_popover(
            &PlusMenuProps {
                harness_name: ctx.harness_name,
                harness_brand: ctx.harness_brand,
                harness_dot: ctx.harness_dot,
                access_label: ctx.access_label,
                plan_mode: ctx.plan_mode,
                slot_tag: ctx.slot_tag,
            },
            palette,
            state,
            composer,
        ),
        ComposerPopover::Slash => render_slash_popover(
            ctx.draft,
            ctx.slash_commands,
            ctx.inline_selected_idx,
            ctx.slash_scroll,
            ctx.slot_tag,
            palette,
            composer,
        ),
        ComposerPopover::Mention => render_mention_popover(
            &MentionPopoverProps {
                query: extract_mention_query(ctx.draft).unwrap_or(""),
                has_project: !ctx.is_projectless,
                files: ctx.mention_files,
                loading: ctx.mention_loading,
                selected_idx: ctx.inline_selected_idx,
                slot_tag: ctx.slot_tag,
            },
            palette,
            composer,
        ),
        ComposerPopover::Model => render_model_popover(
            &ModelMenuProps {
                harnesses: ctx.harnesses,
                disabled_harnesses: ctx.disabled_harnesses,
                selected_harness_id: ctx.selected_harness_id,
                models: ctx.models,
                most_rows: ctx.most_model_rows,
                is_chosen_harness: ctx.is_chosen_harness,
                models_loading: ctx.models_loading,
                selected_model_id: ctx.selected_model_id,
                selected_effort: ctx.selected_effort,
                starred_models: ctx.starred_models,
                flyout: ctx.model_flyout,
                flyout_from_hover: ctx.flyout_from_hover,
                narrow: ctx.narrow,
                chat_key: ctx.chat_key,
                slot_tag: ctx.slot_tag,
            },
            palette,
            state,
            composer,
        ),
        ComposerPopover::Context => render_context_popover(ctx.usage, palette),
        ComposerPopover::Device => {
            render_device_popover(ctx.device_prefs, ctx.slot_tag, palette, state, composer)
        }
        ComposerPopover::Project => render_project_popover(
            &ProjectPopoverProps {
                projects: ctx.projects,
                active_project_id: ctx.active_project_id,
                is_projectless: ctx.is_projectless,
                filter_query: ctx.project_filter,
                slot_tag: ctx.slot_tag,
            },
            project_filter_input,
            palette,
            state,
            composer,
        ),
        ComposerPopover::Branch => render_branch_popover(
            &BranchPopoverProps {
                active_project: ctx.active_project,
                repositories: ctx.repositories,
                branch_list: ctx.branch_list,
                branch_loading: ctx.branch_loading,
                branch_filter: ctx.branch_filter,
                creating_branch: ctx.creating_branch,
                prs: ctx.chat_prs,
                slot_tag: ctx.slot_tag,
            },
            branch_filter_input,
            new_branch_input,
            palette,
            state,
            composer,
        ),
        ComposerPopover::Citations => render_citations_popover(
            ctx.chips,
            ctx.chat_key,
            ctx.slot_tag,
            ctx.narrow,
            palette,
            state,
            composer,
        ),
        ComposerPopover::Carried => div()
            .children(ctx.carried_editor.cloned())
            .into_any_element(),
        ComposerPopover::Access => h_flex()
            .w_full()
            .justify_end()
            .child(render_access_popover(
                &AccessPopoverProps {
                    harness_name: ctx.harness_name,
                    current_mode: ctx.access_mode,
                    admitted: ctx.access_modes,
                    confirm_full_access: ctx.confirm_full_access,
                    chat_key: ctx.chat_key,
                    slot_tag: ctx.slot_tag,
                },
                palette,
                state,
                composer,
            ))
            .into_any_element(),
    }
}
