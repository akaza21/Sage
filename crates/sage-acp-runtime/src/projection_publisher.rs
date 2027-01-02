use sage_acp_core::ProjectionChangedV1;

#[cfg(any(test, feature = "test-support"))]
use super::{MailboxError, ProjectionMailbox, PublishDisposition};
use super::{
    NotificationRecovery, ProjectionNotifier, PublishError, PublishOutcome, StreamTextDelta,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnNotice {
    None,
    Possible,
}

impl TurnNotice {
    pub(crate) fn possible_if(condition: bool) -> Self {
        if condition {
            Self::Possible
        } else {
            Self::None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionPublishStatus {
    Published,
    Coalesced,
    BootstrapRequired,
    RecoveryRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionPublishError {
    #[error("projection notification revision must be positive")]
    InvalidRevision,
}

pub trait ProjectionPublisher: Send + Sync {
    fn publish_committed(
        &self,
        event: ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError>;

    fn publish_committed_with(
        &self,
        event: ProjectionChangedV1,
        _turn_notice: TurnNotice,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        self.publish_committed(event)
    }

    fn publish_stream_delta(&self, _delta: StreamTextDelta) {}

    fn publish_committed_with_delta_hint(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
        _text_delta_only: bool,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        self.publish_committed_with(event, turn_notice)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProjectionPublisher for ProjectionMailbox {
    fn publish_committed(
        &self,
        event: ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        ProjectionMailbox::publish_committed(self, event)
            .map(mailbox_status)
            .map_err(mailbox_error)
    }
}

impl ProjectionPublisher for ProjectionNotifier {
    fn publish_committed(
        &self,
        event: ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        ProjectionNotifier::publish_committed(self, event)
            .map(notifier_status)
            .map_err(notifier_error)
    }

    fn publish_committed_with(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        ProjectionNotifier::publish_committed_with(self, event, turn_notice)
            .map(notifier_status)
            .map_err(notifier_error)
    }

    fn publish_stream_delta(&self, delta: StreamTextDelta) {
        ProjectionNotifier::publish_stream_delta(self, delta);
    }

    fn publish_committed_with_delta_hint(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
        text_delta_only: bool,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        ProjectionNotifier::publish_committed_with_delta_hint(
            self,
            event,
            turn_notice,
            text_delta_only,
        )
        .map(notifier_status)
        .map_err(notifier_error)
    }
}

#[cfg(any(test, feature = "test-support"))]
fn mailbox_status(status: PublishDisposition) -> ProjectionPublishStatus {
    match status {
        PublishDisposition::Published => ProjectionPublishStatus::Published,
        PublishDisposition::Coalesced => ProjectionPublishStatus::Coalesced,
        PublishDisposition::BootstrapRequired => ProjectionPublishStatus::BootstrapRequired,
    }
}

fn notifier_status(status: PublishOutcome) -> ProjectionPublishStatus {
    match status {
        PublishOutcome::Scheduled => ProjectionPublishStatus::Published,
        PublishOutcome::Coalesced | PublishOutcome::SuppressedInactive => {
            ProjectionPublishStatus::Coalesced
        }
        PublishOutcome::BootstrapRequired => ProjectionPublishStatus::BootstrapRequired,
        PublishOutcome::RecoveryRequired(
            NotificationRecovery::TupleContention | NotificationRecovery::SinkFailure,
        )
        | PublishOutcome::Shutdown => ProjectionPublishStatus::RecoveryRequired,
    }
}

#[cfg(any(test, feature = "test-support"))]
fn mailbox_error(_: MailboxError) -> ProjectionPublishError {
    ProjectionPublishError::InvalidRevision
}

fn notifier_error(_: PublishError) -> ProjectionPublishError {
    ProjectionPublishError::InvalidRevision
}
