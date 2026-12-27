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
}

use sage_host_protocol::id::{HostId, HostInstanceId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::surface) enum HostFilter {
    #[default]
    All,
    Host(HostId),
}

impl HostFilter {
    pub(super) fn from_saved(saved: Option<&str>) -> Self {
        match saved {
            None | Some("") => Self::All,
            Some("local") => Self::Host(HostId::Local),
            Some(id) => match HostInstanceId::parse(id) {
                Ok(iid) => Self::Host(HostId::Remote(iid)),
                Err(_) => Self::All,
            },
        }
    }

    pub(super) fn to_saved(self) -> Option<String> {
        match self {
            Self::All => None,
            Self::Host(HostId::Local) => Some("local".to_owned()),
            Self::Host(HostId::Remote(iid)) => Some(iid.to_string()),
        }
    }

    pub(super) fn shows(&self, host_id: HostId) -> bool {
        match self {
            Self::All => true,
            Self::Host(target) => *target == host_id,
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
