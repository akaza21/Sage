//! Active composer popover router keeping `dispatch.rs` focused on availability and send logic.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, IntoElement, ParentElement, Styled, Window, div,
};
use gpui_component::h_flex;
use gpui_component::input::InputState;

use super::branch_menu::render_branch_popover;
use super::citation_popover::render_citations_popover;
use super::context_popover::render_context_popover;
use super::dispatch::extract_mention_query;
use super::inline_popovers::{render_mention_popover, render_slash_popover};
use super::location_menus::render_device_popover;
use super::model_menu::render_model_popover;
use super::popovers::{ActivePopoverCtx, render_access_popover, render_plus_popover};
use super::project_menu::{ProjectPopoverProps, render_project_popover};
use super::queued::composer_popover_id;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::slot_chat_key;
use crate::popover::PopoverDismissRegistry;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::picks;

pub(super) fn opens(
    composer: &Entity<ComposerView>,
    menu: ComposerPopover,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    picks(composer, move |c, window, cx| {
        c.toggle_popover(menu, window, cx)
    })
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
        ComposerPopover::Plus => render_plus_popover(ctx, palette, composer),
        ComposerPopover::Slash => render_slash_popover(ctx, palette, composer),
        ComposerPopover::Mention => {
            let query = extract_mention_query(ctx.draft).unwrap_or("");
            render_mention_popover(query, ctx, palette, composer)
        }
        ComposerPopover::Model => render_model_popover(ctx, palette, composer),
        ComposerPopover::Context => render_context_popover(ctx.usage, palette),
        ComposerPopover::Device => {
            render_device_popover(ctx.device_prefs, ctx.slot_tag, palette, composer)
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
            composer,
        ),
        ComposerPopover::Branch => render_branch_popover(
            ctx,
            branch_filter_input,
            new_branch_input,
            palette,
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
            .child(render_access_popover(ctx, palette, composer))
            .into_any_element(),
    }
}
