use std::{future::Future, pin::Pin};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_project::ProjectRootAuthority;

use crate::types::{TerminalError, TerminalScope};

/// Guard returned by [`TerminalAuthority`] while a terminal operation executes
/// under an active project generation.
pub type ProjectLeaseGuard<'a> = Box<dyn Send + 'a>;

pub type TerminalAuthorityFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, TerminalError>> + Send + 'a>>;

/// Narrow host seam that authorizes a terminal scope against the active
/// project generation and resolves its canonical launch root.
pub trait TerminalAuthority: Send + Sync {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>>;

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)>;
}
