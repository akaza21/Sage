use gpui::{App, Context};

use super::SettingsView;
use super::nav::{ALL_SECTIONS, SettingsSection, section_matches_query};

impl SettingsView {
    pub(super) fn listed_sections(&self, cx: &App) -> Vec<SettingsSection> {
        let query = self.search_input.read(cx).value();
        ALL_SECTIONS
            .into_iter()
            .filter(|section| section_matches_query(*section, &query))
            .collect()
    }

    pub(super) fn shown_section(&self, listed: &[SettingsSection]) -> Option<SettingsSection> {
        listed
            .contains(&self.active_section)
            .then_some(self.active_section)
            .or_else(|| listed.first().copied())
    }

    pub(crate) fn close_innermost_open_part(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = match self.shown_section(&self.listed_sections(cx)) {
            Some(SettingsSection::Data) => {
                self.confirm_delete_archived.take().is_some()
                    || (!self.stale_busy && self.stale_preview_count.take().is_some())
            }
            Some(SettingsSection::Passwords) => {
                self.confirm_delete_credential.take().is_some()
                    || std::mem::take(&mut self.confirm_delete_all_passwords)
            }
            Some(SettingsSection::Browser) => {
                self.confirm_delete_pinned.take().is_some()
                    || self.editing_pinned_app_id.take().is_some()
                    || (!self.browser_data.clear_busy
                        && std::mem::take(&mut self.browser_data.clear_modal_open))
            }
            Some(SettingsSection::Harnesses) => {
                self.close_custom_acp_form_keeping_draft()
                    || self.close_harness_details_keeping_draft()
            }
            _ => false,
        };
        if closed {
            cx.notify();
        }
        closed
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
