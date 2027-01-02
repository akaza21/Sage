use gpui::{App, Context, Window};

use super::SettingsView;
use super::nav::{SettingsSection, sections_matching};

impl SettingsView {
    pub(super) fn listed_sections(&self, cx: &App) -> Vec<SettingsSection> {
        sections_matching(&self.search_input.read(cx).value())
    }

    pub(super) fn shown_section(&self, listed: &[SettingsSection]) -> Option<SettingsSection> {
        listed
            .contains(&self.active_section)
            .then_some(self.active_section)
            .or_else(|| listed.first().copied())
    }

    pub(crate) fn close_innermost_open_part(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let closed = self.open_popover.take().is_some()
            || self.confirming.take().is_some()
            || self.close_open_part(cx)
            || self.clear_search(window, cx);
        if closed {
            cx.notify();
        }
        closed
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_searching = !self.search_input.read(cx).value().is_empty();
        if is_searching {
            self.search_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        is_searching
    }

    fn close_open_part(&mut self, cx: &App) -> bool {
        match self.shown_section(&self.listed_sections(cx)) {
            Some(SettingsSection::Data) => {
                !self.stale_busy && self.stale_preview_count.take().is_some()
            }
            Some(SettingsSection::Browser) => {
                self.editing_pinned_app_id.take().is_some()
                    || (!self.browser_data.clear_busy
                        && std::mem::take(&mut self.browser_data.clear_modal_open))
            }
            Some(SettingsSection::Harnesses) => {
                self.close_custom_acp_form_keeping_draft()
                    || self.review_path_harness_id.take().is_some()
                    || self.close_harness_details_keeping_draft()
            }
            Some(SettingsSection::Voice) => self.expanded_voice_model_id.take().is_some(),
            Some(SettingsSection::Passwords) => {
                std::mem::take(&mut self.passwords_vault_open)
                    || std::mem::take(&mut self.passwords_import_open)
                    || std::mem::take(&mut self.passwords_providers_open)
            }
            Some(SettingsSection::RemoteHosts) => {
                std::mem::take(&mut self.remote_hosts.form_open)
                    || std::mem::take(&mut self.remote_hosts.pair_open)
                    || std::mem::take(&mut self.remote_hosts.prefs_open)
                    || std::mem::take(&mut self.remote_hosts.sharing_open)
            }
            _ => false,
        }
    }

    fn close_custom_acp_form_keeping_draft(&mut self) -> bool {
        let closed = !self.custom_acp_busy && std::mem::take(&mut self.custom_acp_form_open);
        self.custom_acp_draft_kept |= closed;
        closed
    }

    fn close_harness_details_keeping_draft(&mut self) -> bool {
        let Some(harness_id) = self.expanded_harness_id.take() else {
            return false;
        };
        self.harness_draft_for = Some(harness_id);
        self.harness_mcp = None;
        self.clear_harness_verify_state();
        true
    }
}
