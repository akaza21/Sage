use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{AcpChatPage, StoreError};

use super::{
    AcpService,
    renderer_recreation::RendererRecreationNativeSnapshot,
    renderer_recreation_packet::{
        RendererRecreationPacketAdmitError, admit_renderer_recreation_frontend_packet,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendererRecreationPairError {
    NativeInvariant,
    PageIdentity,
    StaleRevision,
    Frontend(RendererRecreationPacketAdmitError),
    AnnouncementPair,
    ProjectionSlots,
    Snapshot,
    FrontendRead,
}

impl From<StoreError> for RendererRecreationPairError {
    fn from(_: StoreError) -> Self {
        Self::Snapshot
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendererReloadError {
    Failed,
}

#[cfg(any(test, feature = "test-support"))]
pub trait RendererReload {
    fn reload_main(&self) -> Result<(), RendererReloadError>;
}

pub(crate) trait RendererRecreationAfterPage {
    fn after_page(
        &self,
        service: &AcpService,
        project_id: SageProjectId,
        chat_id: SageChatId,
    ) -> Result<AcpChatPage, StoreError>;
}

pub(crate) struct LoadChatPageAfterEvidence;

impl RendererRecreationAfterPage for LoadChatPageAfterEvidence {
    fn after_page(
        &self,
        service: &AcpService,
        project_id: SageProjectId,
        chat_id: SageChatId,
    ) -> Result<AcpChatPage, StoreError> {
        service.load_chat_page(project_id, chat_id, None)
    }
}

pub trait RendererRecreationFrontendPacket {
    fn after_frontend_packet(&self) -> Result<String, RendererRecreationPairError>;
}

pub(crate) fn pair_renderer_recreation(
    before: &RendererRecreationNativeSnapshot,
    after: &RendererRecreationNativeSnapshot,
    before_revision: i64,
    after_page: (&SageProjectId, &SageChatId, i64),
    after_frontend: &str,
) -> Result<(), RendererRecreationPairError> {
    if before != after {
        return Err(RendererRecreationPairError::NativeInvariant);
    }
    if after_page.0 != before.project_id() || after_page.1 != before.chat_id() {
        return Err(RendererRecreationPairError::PageIdentity);
    }
    if after_page.2 < before_revision {
        return Err(RendererRecreationPairError::StaleRevision);
    }
    if after_page.2 != after.chat_projection_revision() {
        return Err(RendererRecreationPairError::StaleRevision);
    }
    let packet = admit_renderer_recreation_frontend_packet(after_frontend)
        .map_err(RendererRecreationPairError::Frontend)?;
    if !packet.is_announcement_pair() {
        return Err(RendererRecreationPairError::AnnouncementPair);
    }
    if packet.projection_slots() < 1 || packet.projection_slots() > 2 {
        return Err(RendererRecreationPairError::ProjectionSlots);
    }
    Ok(())
}

pub fn pair_renderer_recreation_after_observed_reload<F>(
    service: &AcpService,
    before: RendererRecreationNativeSnapshot,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    frontend: &F,
) -> Result<(), RendererRecreationPairError>
where
    F: RendererRecreationFrontendPacket,
{
    let page =
        LoadChatPageAfterEvidence.after_page(service, project_id.clone(), chat_id.clone())?;
    let after_revision = i64::try_from(page.projection_revision.get())
        .map_err(|_| RendererRecreationPairError::Snapshot)?;
    let after_frontend = frontend.after_frontend_packet()?;
    let after = service.renderer_recreation_native_snapshot(project_id, chat_id)?;
    pair_renderer_recreation(
        &before,
        &after,
        before.chat_projection_revision(),
        (&page.project_id, &page.chat_id, after_revision),
        &after_frontend,
    )
}
