//! The buttons below a message: Copy, Retry, Fork and Rewind.

use gpui::{
    AnyElement, Div, Entity, InteractiveElement as _, SharedString, Stateful, Styled as _, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, Icon, IconName, Placement, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::age_clock::{AgeClock, render_relative_age};
use super::turn_ctx::TurnRenderCtx;
use sage_gpui_core::state::{SentPrompt, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{KeyboardStop as _, copy_and_toast, ghost_icon_button};

pub(super) fn button_row(id: &'static str) -> Stateful<Div> {
    h_flex().id(id).show_when_reached().gap(px(6.0))
}

pub(super) fn message_time(
    key: impl Into<SharedString>,
    at: i64,
    clock: &Entity<AgeClock>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    render_relative_age(key, at, clock, palette.text_muted)
}

pub(super) fn icon_button(id: String, icon: impl Into<Icon>, tip: &'static str) -> Button {
    let selector = id.clone();
    ghost_icon_button(id, icon, tip)
        .debug_selector(|| selector)
        .tooltip_placement(Placement::Bottom)
}

pub(super) fn copy_button(
    id: String,
    tip: &'static str,
    toast: &'static str,
    text: &str,
    state: &Entity<WorkbenchState>,
) -> Button {
    let (text, state) = (text.to_owned(), state.clone());
    icon_button(id, IconName::Copy, tip)
        .on_click(move |_, _, cx| copy_and_toast(&state, text.clone(), toast, cx))
}

impl TurnRenderCtx<'_> {
    /// Sends `prompt` again. The latest turn is taken back for that if `is_first`, its first prompt.
    pub(super) fn retry_button(
        &self,
        id: String,
        prompt: SentPrompt,
        is_first: bool,
    ) -> Option<Button> {
        let rewinds = is_first && self.turn_actions.retry_uses_rewind;
        let tip = if rewinds {
            "Retry from here (rewinds latest turn)"
        } else {
            "Retry prompt"
        };
        let (chat, session, turn) = self.turn_ids()?;
        let state = self.pane_ref.state.clone();
        let button = icon_button(id, AssetIcon::RefreshCw, tip);
        Some(button.on_click(move |_, _, cx| {
            let (chat, session, turn) = (chat.clone(), session.clone(), turn.clone());
            let prompt = prompt.clone();
            state.update(cx, |s, cx| {
                if rewinds {
                    s.rewind_chat_to_turn(chat, session, turn, false, Some(prompt), cx);
                } else {
                    s.retry_turn(chat, session, turn, prompt, cx);
                }
            });
        }))
    }

    pub(super) fn fork_button(&self, kind: &str) -> Option<Button> {
        let actions = &self.turn_actions;
        let (chat, _, turn) = self.turn_ids()?;
        let tip = match actions.fork_disabled_reason {
            None if !actions.can_fork => return None,
            _ if actions.in_flight => "Waking session…",
            reason => reason.unwrap_or("Fork from here"),
        };
        let id = format!("{kind}-{}-{turn}", self.pane_ref.slot.tag());
        let button = icon_button(id, AssetIcon::GitBranch, tip);
        if actions.in_flight || actions.fork_disabled_reason.is_some() {
            return Some(button.loading(actions.in_flight).disabled(true));
        }
        let state = self.pane_ref.state.clone();
        Some(button.on_click(move |_, _, cx| {
            let (chat, turn) = (chat.clone(), turn.clone());
            state.update(cx, |s, cx| s.fork_chat_from_turn(chat, turn, cx));
        }))
    }

    /// The ids of the chat, the session and the turn, where a chat is shown.
    pub(super) fn turn_ids(&self) -> Option<(String, String, String)> {
        let (session, turn) = (self.turn.session_id.as_str(), self.turn.id.as_str());
        Some((
            self.chat_id?.to_owned(),
            session.to_owned(),
            turn.to_owned(),
        ))
    }
}
