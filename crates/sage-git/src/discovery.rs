//! Recognition uses filesystem metadata only. This module does not invoke Git
//! CLI, follow directory reparse/symlinks, or scan curated vendor/VCS trees.

use sage_domain::repository::RepositoryRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootDiscovery {
    pub refs: Vec<RepositoryRef>,
    pub truncated: bool,
    /// The root is outside any Git work tree and `refs` are its direct child
    /// repositories, sorted by path.
    pub child_repositories: bool,
}
