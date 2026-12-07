use super::AcpService;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::store::StoreError;
pub use sage_acp_store::store::renderer_recreation::RendererRecreationNativeSnapshot;
use sage_db::database::PinnedReader;

#[derive(Debug, Clone, Copy)]
pub struct RendererRecreationUsage {
    runtime_slot_active: u8,
    live_trees: u32,
    live_descendants: u32,
}

impl AcpService {
    pub fn renderer_recreation_native_snapshot(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
    ) -> Result<RendererRecreationNativeSnapshot, StoreError> {
        let usage = self.renderer_recreation_usage();
        self.renderer_recreation_snapshot_on(None, project_id, chat_id, usage)
    }

    pub fn renderer_recreation_usage(&self) -> RendererRecreationUsage {
        let (live_trees, live_descendants) =
            sage_acp_core::process::TreeCapacityPool::global().observation_usage();
        RendererRecreationUsage {
            runtime_slot_active: u8::try_from(self.live_runtime_count()).unwrap_or(u8::MAX),
            live_trees,
            live_descendants,
        }
    }

    pub fn renderer_recreation_snapshot_on(
        &self,
        pinned: Option<&PinnedReader>,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        usage: RendererRecreationUsage,
    ) -> Result<RendererRecreationNativeSnapshot, StoreError> {
        let capture = |connection: &_| {
            RendererRecreationNativeSnapshot::capture(
                connection,
                project_id,
                chat_id,
                usage.runtime_slot_active,
                usage.live_trees,
                usage.live_descendants,
            )
        };
        match pinned {
            Some(reader) => capture(&**reader),
            None => capture(&*self.database.connection()),
        }
    }
}
