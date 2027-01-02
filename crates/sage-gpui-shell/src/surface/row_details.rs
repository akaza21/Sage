use gpui::SharedString;
use sage_ui_model::HarnessMark;

use sage_gpui_chat::agent::format_relative_age;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::ui::Status;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct RowDetails {
    pub(super) project: bool,
    pub(super) computer: bool,
    pub(super) status: bool,
    pub(super) age: bool,
    agent: bool,
}

impl RowDetails {
    pub(super) const fn new(state: &WorkbenchState) -> Self {
        let shown = &state.sidebar_enrichment;
        Self {
            project: shown.show_project,
            computer: shown.show_device,
            status: state.sidebar_show_badges,
            age: state.sidebar_show_timestamps,
            agent: shown.show_harness,
        }
    }

    pub(super) const fn shows(self, status: Status) -> bool {
        self.status || matches!(status, Status::Failed | Status::Interrupted | Status::Done)
    }

    pub(super) fn place(self, project: &str, computer: &str) -> SharedString {
        match (self.project, self.computer) {
            (true, true) => format!("{project} · {computer}").into(),
            (true, false) => project.to_owned().into(),
            (false, true) => computer.to_owned().into(),
            (false, false) => SharedString::default(),
        }
    }

    pub(super) fn mark(self, mark: Option<HarnessMark>) -> Option<HarnessMark> {
        mark.filter(|_| self.agent)
    }

    pub(super) fn agent(self, name: Option<SharedString>) -> Option<SharedString> {
        name.filter(|_| self.agent)
    }

    pub(super) fn age(self, updated_at: i64, now_ms: i64) -> Option<String> {
        self.age
            .then(|| format_relative_age(Some(updated_at), now_ms))
    }
}
