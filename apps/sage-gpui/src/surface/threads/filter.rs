use std::cmp::Reverse;
use std::sync::Arc;

use sage_acp_store::ListedThread;
use sage_workbench_store::SidebarEnrichment;

use crate::state::ThreadRow;
use crate::ui::Status;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::surface) enum ThreadFilter {
    #[default]
    Open,
    Inbox,
    Running,
    Interrupted,
    Done,
    All,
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

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Inbox => "Inbox",
            Self::Running => "Running",
            Self::Interrupted => "Interrupted",
            Self::Done => "Done",
            Self::All => "All",
        }
    }

    pub(super) fn from_label(label: &str) -> Option<Self> {
        Self::EACH.into_iter().find(|each| each.label() == label)
    }

    pub(super) const fn selector(self) -> &'static str {
        match self {
            Self::Open => "threads-filter-open",
            Self::Inbox => "threads-filter-inbox",
            Self::Running => "threads-filter-running",
            Self::Interrupted => "threads-filter-interrupted",
            Self::Done => "threads-filter-done",
            Self::All => "threads-filter-all",
        }
    }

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ThreadOrder {
    #[default]
    LastActivity,
    DateCreated,
}

impl ThreadOrder {
    pub(super) const EACH: [Self; 2] = [Self::LastActivity, Self::DateCreated];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::LastActivity => "Last activity",
            Self::DateCreated => "Date created",
        }
    }

    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::LastActivity => SidebarEnrichment::SORT_LAST_ACTIVITY,
            Self::DateCreated => SidebarEnrichment::SORT_CREATED,
        }
    }

    pub(super) fn from_key(key: &str) -> Self {
        let mut each = Self::EACH.into_iter();
        each.find(|each| each.key() == key).unwrap_or_default()
    }

    pub(super) fn arrange(self, rows: &mut [&Arc<ThreadRow>]) {
        if self == Self::DateCreated {
            rows.sort_by_key(|row| Reverse(row.thread.created_at));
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
