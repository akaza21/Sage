use sage_acp_store::ListedThread;
use sage_core::text_enum;

use crate::ui::Status;

text_enum! {
    #[derive(Default)]
    pub(in crate::surface) enum ThreadFilter {
        #[default]
        Open => "Open",
        Inbox => "Inbox",
        Running => "Running",
        Interrupted => "Interrupted",
        Done => "Done",
        All => "All",
    }
}

impl ThreadFilter {
    pub(super) const EACH: [Self; 6] = [
        Self::Open,
        Self::Inbox,
        Self::Running,
        Self::Interrupted,
        Self::Done,
        Self::All,
    ];

    pub(in crate::surface) fn shows(self, status: Option<Status>) -> bool {
        match self {
            Self::Open => status != Some(Status::Done),
            Self::Inbox => matches!(
                status,
                Some(Status::NeedsInput | Status::Review | Status::Failed)
            ),
            Self::Running => matches!(status, Some(Status::Running | Status::Waiting)),
            Self::Interrupted => status == Some(Status::Interrupted),
            Self::Done => status == Some(Status::Done),
            Self::All => true,
        }
    }

    pub(super) fn shows_thread(
        self,
        status: Option<Status>,
        side_statuses: &[Option<Status>],
    ) -> bool {
        if self.shows(status) {
            return true;
        }
        if status == Some(Status::Done) {
            return false;
        }
        match self {
            Self::Inbox => side_statuses
                .iter()
                .any(|s| matches!(s, Some(Status::NeedsInput | Status::Failed))),
            Self::Running => side_statuses
                .iter()
                .any(|s| matches!(s, Some(Status::Running | Status::Waiting))),
            Self::Interrupted => side_statuses
                .iter()
                .any(|s| *s == Some(Status::Interrupted)),
            Self::Open | Self::Done | Self::All => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::surface) enum ProjectFilter {
    #[default]
    All,
    Project(String),
    NoProject,
}

impl ProjectFilter {
    pub(super) fn from_saved(saved: Option<&str>) -> Self {
        match saved {
            None => Self::All,
            Some("") => Self::NoProject,
            Some(id) => Self::Project(id.to_owned()),
        }
    }

    pub(super) fn to_saved(&self) -> Option<String> {
        match self {
            Self::All => None,
            Self::NoProject => Some(String::new()),
            Self::Project(id) => Some(id.clone()),
        }
    }

    pub(super) fn shows(&self, thread: &ListedThread) -> bool {
        match self {
            Self::All => true,
            Self::Project(id) => *id == thread.project_id,
            Self::NoProject => thread.project_name.is_none(),
        }
    }
}

pub(in crate::surface) fn project_label(thread: &ListedThread) -> &str {
    thread.project_name.as_deref().unwrap_or("No project")
}
