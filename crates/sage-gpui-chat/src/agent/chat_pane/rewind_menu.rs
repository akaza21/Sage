//! The Rewind button of a message, and the choice it asks for when more than this turn would go.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Disableable as _, IconName, h_flex};

use super::ChatPane;
use super::message_buttons::icon_button;
use super::turn_ctx::TurnRenderCtx;
use sage_gpui_core::popover::{PopoverDismissRegistry, closing};
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{ghost_icon_button, words};

const MENU: &str = "rewind-menu";

fn close(pane: &mut ChatPane) -> bool {
    pane.rewind_menu_turn_id.take().is_some()
}

impl ChatPane {
    pub(super) fn dismiss_rewind_menu_overlay(&mut self, cx: &mut Context<Self>) {
        if close(self) {
            cx.notify();
        } else {
            cx.propagate();
        }
    }
}

impl TurnRenderCtx<'_> {
    pub(super) fn rewind_control(&self) -> Option<AnyElement> {
        let actions = &self.turn_actions;
        let refusal = actions.rewind_disabled_reason;
        if !actions.can_rewind_conversation && refusal.is_none() {
            return None;
        }
        let (chat, session, turn) = self.turn_ids()?;
        let id = format!("rewind-u-{}-{turn}", self.pane_ref.slot.tag());
        if actions.in_flight || refusal.is_some() {
            let tip = refusal.filter(|_| !actions.in_flight).unwrap_or("Working…");
            let button = icon_button(id, IconName::Undo2, tip);
            let button = button.loading(actions.in_flight).disabled(true);
            return Some(button.into_any_element());
        }
        let has_unloaded = self.pane_ref.earlier_turns.has_newer_unloaded();
        let needs_choice = actions.can_rewind_files
            || actions.files_stay_changed
            || actions.turns_removed > 1
            || has_unloaded;
        if needs_choice && self.pane_ref.rewind_menu_turn_id.as_ref() != Some(&turn) {
            let pane = self.pane.clone();
            let button = icon_button(id, IconName::Undo2, "Rewind to before this message…");
            let button = button.on_click(move |_, window, cx| {
                if !PopoverDismissRegistry::should_open_on_toggle(MENU, false, window, cx) {
                    return;
                }
                PopoverDismissRegistry::register(MENU, Rc::new(closing(&pane, close)), cx);
                pane.update(cx, |pane, cx| {
                    pane.rewind_menu_turn_id = Some(turn.clone());
                    cx.notify();
                });
            });
            return Some(button.into_any_element());
        }
        let state = self.pane_ref.state.clone();
        let rewind = move |restore_files: bool, cx: &mut App| {
            let (chat, session, turn) = (chat.clone(), session.clone(), turn.clone());
            state.update(cx, |s, cx| {
                s.rewind_chat_to_turn(chat, session, turn, restore_files, None, cx);
            });
        };
        if needs_choice {
            return Some(self.rewind_choice(&id, has_unloaded, rewind));
        }
        let button = icon_button(id, IconName::Undo2, "Rewind to before this message");
        let button = button.on_click(move |_, _, cx| rewind(false, cx));
        Some(button.into_any_element())
    }

    fn rewind_choice(
        &self,
        id: &str,
        has_unloaded: bool,
        rewind: impl Fn(bool, &mut App) + Clone + 'static,
    ) -> AnyElement {
        let (actions, palette) = (&self.turn_actions, self.palette);
        let place = format!("{}-{}", self.pane_ref.slot.tag(), self.turn.id.as_str());
        let removed = match (actions.turns_removed.saturating_sub(1), has_unloaded) {
            (0, false) => None,
            (0, true) => Some("Removes later turns not loaded:".to_owned()),
            (1, false) => Some("Removes 1 later turn:".to_owned()),
            (n, false) => Some(format!("Removes {n} later turns:")),
            (n, true) => Some(format!("Removes {n} and later turns not loaded:")),
        };
        let stay = if actions.can_rewind_files {
            "Files changed by commands stay as they are"
        } else {
            "Changed files stay as they are"
        };
        let warning = match removed {
            removed if !actions.files_stay_changed => removed,
            None => Some(format!("{stay}:")),
            Some(removed) => Some(format!("{stay}. {removed}")),
        };
        let keep_label = if actions.can_rewind_files || actions.files_stay_changed {
            "Conversation only"
        } else {
            "Confirm rewind"
        };
        let pane = self.pane.clone();
        let close_menu = move |cx: &mut App| {
            PopoverDismissRegistry::unregister(MENU, cx);
            closing(&pane, close)(cx);
        };
        let choice = |suffix: &str, label, color, restore_files| {
            let (close_menu, rewind) = (close_menu.clone(), rewind.clone());
            let (selector, hover) = (format!("rewind-choice-{suffix}-{place}"), palette.row_hover);
            div()
                .id(SharedString::from(format!("{id}-{suffix}")))
                .debug_selector(|| selector)
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .text_size(ui_px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .hover(move |choice| choice.bg(hover))
                .on_click(move |_, _, cx| {
                    close_menu(cx);
                    rewind(restore_files, cx);
                })
                .child(label)
        };
        let restore = (actions.can_rewind_files)
            .then(|| choice("files", "Restore files", palette.warning, true));
        let keep = choice("conv", keep_label, palette.text_primary, false);
        let cancel = ghost_icon_button(format!("{id}-cancel"), IconName::Close, "Cancel rewind");
        h_flex()
            .id(SharedString::from(format!("{id}-menu")))
            .debug_selector(|| format!("rewind-menu-{place}"))
            .min_w_0()
            .max_w_full()
            .flex_wrap()
            .gap(px(4.0))
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(6.0))
            .bg(palette.surface_elevated)
            .border_1()
            .border_color(palette.hairline_strong)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(|ev, _, cx| {
                PopoverDismissRegistry::dismiss_outside(MENU, ev.position, cx);
            })
            .children(warning.map(|warning| words(11.0, palette.text_muted, warning).min_w_0()))
            .child(keep)
            .children(restore)
            .child(cancel.on_click(move |_, _, cx| close_menu(cx)))
            .into_any_element()
    }
}
