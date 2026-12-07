use std::sync::Arc;

pub(crate) const MAX_POPUP_TABS_PER_SESSION: usize = 2;
pub const MAX_AGENT_TABS_PER_SESSION: usize = 8;

pub(crate) type DeveloperRelease = Arc<dyn Fn(bool) + Send + Sync>;
