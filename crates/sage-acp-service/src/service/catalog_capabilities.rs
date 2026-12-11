use std::sync::Arc;

use sage_acp_protocol::{intent::CapabilitySnapshotV1, scheduler::RuntimeOwner};
use sage_db::database::Database;

use sage_acp_core::CatalogLane;
use sage_acp_runtime::{ProjectionPublisher, intersect_capabilities};
use sage_acp_store::{CatalogRefresh, refresh_catalog_capabilities};

pub(crate) struct CatalogCapabilities {
    owner: RuntimeOwner,
    curated: CapabilitySnapshotV1,
    policy: CapabilitySnapshotV1,
    database: Database,
    publisher: Arc<dyn ProjectionPublisher>,
    revision: Option<u64>,
    stored: Option<CapabilitySnapshotV1>,
    awaiting_ready: bool,
    retry: bool,
}

impl CatalogCapabilities {
    pub(crate) fn new(
        owner: RuntimeOwner,
        (curated, policy): (CapabilitySnapshotV1, CapabilitySnapshotV1),
        database: Database,
        publisher: Arc<dyn ProjectionPublisher>,
    ) -> Self {
        Self {
            owner,
            curated,
            policy,
            database,
            publisher,
            revision: None,
            stored: None,
            awaiting_ready: false,
            retry: false,
        }
    }

    fn store(&mut self, advertised: CapabilitySnapshotV1) {
        self.awaiting_ready = false;
        let Ok(clamped) = intersect_capabilities(&self.curated, &advertised, &self.policy) else {
            return;
        };
        let result = refresh_catalog_capabilities(
            &self.database,
            &self.owner,
            &clamped,
            sage_core::time::now_millis(),
        );
        match result {
            Ok(CatalogRefresh::Applied(projection_revision)) => {
                self.stored = Some(advertised);
                let _ = self
                    .publisher
                    .publish_committed(sage_acp_core::ProjectionChangedV1 {
                        project_id: self.owner.project_id.clone(),
                        chat_id: self.owner.chat_id.clone(),
                        session_id: self.owner.session_id.clone(),
                        projection_revision,
                        child_projection_epoch: 0,
                    });
            }
            Ok(CatalogRefresh::Unchanged) => self.stored = Some(advertised),
            Ok(CatalogRefresh::NotReady) => self.awaiting_ready = true,
            Err(_) => {}
        }
    }
}

impl CatalogLane for CatalogCapabilities {
    fn settled(&self, revision: Option<u64>) -> bool {
        self.stored.is_some() && self.revision == revision && !self.retry
    }

    fn session_ready(&mut self) {
        self.retry = self.awaiting_ready;
    }

    fn observe(&mut self, revision: Option<u64>, advertised: Option<CapabilitySnapshotV1>) {
        self.revision = revision;
        self.retry = false;
        let Some(advertised) = advertised else {
            return;
        };
        match &self.stored {
            None => self.stored = Some(advertised),
            Some(stored) if *stored == advertised => self.awaiting_ready = false,
            Some(_) => self.store(advertised),
        }
    }
}
