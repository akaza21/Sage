//! Active composer popover router keeping `dispatch.rs` focused on availability and send logic.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, IntoElement, ParentElement, Styled, Window, div,
};
use gpui_component::h_flex;

use super::branch_menu::render_branch_popover;
use super::branch_ops::start_typing;
use super::citation_popover::render_citations_popover;
use super::context_popover::render_context_popover;
use super::inline_popovers::{render_mention_popover, render_slash_popover};
use super::location_menus::render_device_popover;
use super::model_menu::render_model_popover;
use super::popovers::{ActivePopoverCtx, render_access_popover, render_plus_popover};
use super::project_menu::render_project_popover;
use super::queued::composer_popover_id;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::picks;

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

    pub fn toggle_project_popover_from_hero(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_menu(ComposerPopover::Project, true, window, cx);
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
        self.state
            .update(cx, |s, cx| request_missing_models(s, harness_id, cx));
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
                self.access_change_notice = self.state.update(cx, |s, cx| {
                    s.select_harness_for_chat_with_notice(chat_key, target_hid, cx)
                });
            }
        }
    }

    pub(in crate::agent) fn toggle_popover(
        &mut self,
        target: ComposerPopover,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_menu(target, false, window, cx);
    }

    fn toggle_menu(
        &mut self,
        target: ComposerPopover,
        hero: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = composer_popover_id(self.slot.tag(), target, hero);
        let is_open = self.active_popover == Some(target) && self.project_anchor_hero == hero;
        if !PopoverDismissRegistry::should_open_on_toggle(&id, is_open, window, cx) {
            self.close_popover(window, cx);
            return;
        }
        self.focus_slot_chat(cx);
        self.reset_menus();
        self.project_anchor_hero = hero;
        self.active_popover = Some(target);
        match target {
            ComposerPopover::Project => start_typing(&self.project_filter_input, window, cx),
            ComposerPopover::Branch => self.open_branch_popover(window, cx),
            _ => window.focus(&self.menu_focus, cx),
        }
        if target == ComposerPopover::Model {
            let key = self.chat_key(cx);
            self.state.update(cx, |s, cx| {
                match s.harness_for_chat(&key).map(|h| h.id.clone()) {
                    Some(harness_id) => request_missing_models(s, harness_id, cx),
                    None => s.ensure_selected_models_cached(cx),
                }
            });
        }
        cx.notify();
    }
}

fn request_missing_models(
    s: &mut WorkbenchState,
    harness_id: String,
    cx: &mut Context<WorkbenchState>,
) {
    if s.cached_models_for_harness(&harness_id).is_empty() {
        s.request_harness_models_async(harness_id, cx);
    }
}

pub(super) fn render_active_popover(
    kind: ComposerPopover,
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    match kind {
        ComposerPopover::Plus => render_plus_popover(ctx, palette, composer),
        ComposerPopover::Slash => render_slash_popover(ctx, palette, composer),
        ComposerPopover::Mention => render_mention_popover(ctx, palette, composer),
        ComposerPopover::Model => render_model_popover(ctx, palette, composer),
        ComposerPopover::Context => render_context_popover(ctx.usage, palette),
        ComposerPopover::Device => render_device_popover(
            ctx.state,
            &ctx.state.device_prefs,
            ctx.slot_tag,
            palette,
            composer,
        ),
        ComposerPopover::Project => render_project_popover(ctx.view, palette, composer, ctx.app),
        ComposerPopover::Branch => render_branch_popover(ctx, palette, composer),
        ComposerPopover::Citations => render_citations_popover(
            ctx.chips,
            ctx.chat_key,
            ctx.slot_tag,
            ctx.narrow,
            palette,
            &ctx.view.state,
            composer,
        ),
        ComposerPopover::Carried => div()
            .children(ctx.view.carried_editor.clone())
            .into_any_element(),
        ComposerPopover::Access => h_flex()
            .w_full()
            .justify_end()
            .child(render_access_popover(ctx, palette, composer))
            .into_any_element(),
    }
}
