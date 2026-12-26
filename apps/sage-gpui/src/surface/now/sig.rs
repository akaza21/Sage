//! Change-detection signature for `NowPage::sync`.

use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::HostId;
use sage_workbench_store::UiTheme;

use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::DarkThemePreset;

#[derive(PartialEq)]
pub(super) struct NowSig {
    pub(super) rail_revision: u64,
    pub(super) projection_revision: u64,
    pub(super) threads_revision: u64,
    pub(super) list_revision: u64,
    pub(super) pending: Vec<String>,
    pub(super) failed_sends: usize,
    pub(super) done: usize,
    pub(super) held: usize,
    pub(super) projects: usize,
    pub(super) selections: usize,
    pub(super) bootstrap: (bool, bool),
    pub(super) covered: bool,
    pub(super) look: (UiTheme, DarkThemePreset),
    pub(super) host: (HostId, String, bool, u64, u64),
}

impl NowSig {
    pub(super) fn capture(s: &WorkbenchState) -> Option<Self> {
        let shown =
            s.window_mode == WorkbenchWindowMode::Surface && s.surface_page == SurfacePage::Now;
        let active_host = s.active_host_id();
        shown.then(|| Self {
            rail_revision: s.rail_revision,
            projection_revision: s.projection_revision,
            threads_revision: s.threads_revision(),
            list_revision: s.thread_list().revision(),
            pending: s.pending_send_turns.keys().cloned().collect(),
            failed_sends: s.last_send_errors.len(),
            done: s.done_chat_ids.len(),
            held: s.open_requests.held().len(),
            projects: s.projects.len(),
            selections: s.chat_selections.len(),
            bootstrap: (s.bootstrap_loaded, s.bootstrap_error.is_some()),
            covered: s.overlay.is_some() || s.lightbox.is_some(),
            look: (s.theme, s.dark_preset),
            host: (
                active_host,
                s.host_display_name(&active_host),
                s.is_host_connected(&active_host),
                s.hosts.hosts_revision,
                s.hosts.open_requests_revision,
            ),
        })
    }
}
