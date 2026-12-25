//! Composer focus and draft snapshot accessors on `AgentView` (separated from splitter drag).

use gpui::{Entity, Focusable};

use super::AgentView;
use super::chat_pane::ChatPane;

impl AgentView {
    pub fn composer_snapshot(
        &self,
        secondary: bool,
        cx: &gpui::App,
    ) -> (gpui::FocusHandle, String, bool, bool) {
        let pane = if secondary {
            &self.secondary_chat
        } else {
            &self.primary_chat
        };
        let c = pane.read(cx).composer.read(cx);
        let ta = c.textarea.read(cx);
        (
            ta.focus_handle(cx),
            ta.value().to_string(),
            c.plan_mode,
            c.active_popover == Some(super::composer::ComposerPopover::Model),
        )
    }

    pub fn primary_composer_textarea(
        &self,
        cx: &gpui::App,
    ) -> Entity<gpui_component::input::TextareaState> {
        self.primary_chat
            .read(cx)
            .composer
            .read(cx)
            .textarea
            .clone()
    }

    pub(crate) fn active_composer_textarea(
        &self,
        cx: &gpui::App,
    ) -> Entity<gpui_component::input::TextareaState> {
        let pane = self.active_pane(cx).read(cx);
        pane.composer.read(cx).textarea.clone()
    }

    pub(crate) fn active_pane(&self, cx: &gpui::App) -> &Entity<ChatPane> {
        let secondary = {
            let s = self.state.read(cx);
            s.split_chats.as_ref().is_some_and(|sp| {
                s.active_chat_id.as_deref() == Some(sp.secondary_chat_id.as_str())
            })
        };
        if secondary {
            &self.secondary_chat
        } else {
            &self.primary_chat
        }
    }
}
