use gpui::{Context, FocusHandle, Window};

use super::AgentRightPane;
use crate::state::RightPaneLens;

impl AgentRightPane {
    pub(crate) fn holds(&self, place: &FocusHandle, window: &Window) -> bool {
        self.focus.contains(place, window)
    }

    pub(crate) fn take_keyboard(
        &self,
        nearest: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *nearest != self.focus {
            window.focus(nearest, cx);
        } else if self.state.read(cx).right_pane_lens == RightPaneLens::NewTab {
            self.new_tab_url_input
                .update(cx, |input, cx| input.focus(window, cx));
        } else if let RightPaneLens::Browser(id) = self.state.read(cx).right_pane_lens
            && let Some(browser) = self.browsers.get(&id)
        {
            browser.update(cx, |browser, cx| browser.take_keyboard(window, cx));
        } else {
            window.focus(&self.active_tab_focus, cx);
        }
    }

    pub(super) fn show_opened_site(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_browser_tabs_lifecycle(window, cx);
        if self.focus.contains_focused(window, cx)
            && let RightPaneLens::Browser(id) = self.state.read(cx).right_pane_lens
            && let Some(browser) = self.browsers.get(&id)
        {
            browser.update(cx, |browser, cx| browser.take_keyboard(window, cx));
        }
    }
}
