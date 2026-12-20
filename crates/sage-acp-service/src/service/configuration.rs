use std::sync::Arc;

use crate::service::registry::BindingRegistry;
use sage_acp_runtime::{NotificationSink, ProjectionNotifier};
use sage_acp_store::StoreError;
use sage_db::database::Database;

#[cfg(any(test, feature = "test-support"))]
use sage_binding_codex::CodexBindingRegistration;

#[cfg(all(windows, feature = "fixture"))]
use super::CharacterizationBinding;
use super::{AcpHost, AcpService};

#[derive(Default)]
pub struct ServiceHostConfig {
    pub host: Option<Arc<dyn AcpHost>>,
    pub title_settings: Option<sage_acp_core::TitleSettings>,
}

pub(super) struct ServiceConfiguration {
    pub(super) registry: Arc<BindingRegistry>,
    pub(super) host_config: ServiceHostConfig,
    #[cfg(all(windows, feature = "fixture"))]
    pub(super) characterization: Option<CharacterizationBinding>,
}

impl AcpService {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(database: Database) -> Result<Self, StoreError> {
        Self::new_with_registry_for_test(database, Arc::new(BindingRegistry::default()))
    }

    pub fn new_with_notification_sink_and_registry(
        database: Database,
        sink: Arc<dyn NotificationSink>,
        registry: Arc<BindingRegistry>,
        host_config: ServiceHostConfig,
    ) -> Result<Self, StoreError> {
        let (supervisor, delegation) =
            crate::delegation::supervisor::DelegationSupervisor::new(database.clone(), None, None);
        sage_core::rt::spawn(supervisor.run());
        let observed = Arc::new(crate::delegation::observer::DelegationObserver::new(
            sink,
            delegation.clone(),
        ));
        let notifier = Arc::new(ProjectionNotifier::start_with(
            observed,
            sage_core::rt::spawn,
        ));
        Self::build(
            database,
            notifier.clone(),
            Some(notifier),
            delegation,
            ServiceConfiguration {
                registry,
                host_config,
                #[cfg(all(windows, feature = "fixture"))]
                characterization: None,
            },
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new_with_registry_for_test(
        database: Database,
        registry: Arc<BindingRegistry>,
    ) -> Result<Self, StoreError> {
        let (_supervisor, delegation) =
            crate::delegation::supervisor::DelegationSupervisor::new(database.clone(), None, None);
        Self::build(
            database,
            Arc::new(sage_acp_runtime::ProjectionMailbox::default()),
            None,
            delegation,
            ServiceConfiguration {
                registry,
                host_config: ServiceHostConfig::default(),
                #[cfg(all(windows, feature = "fixture"))]
                characterization: None,
            },
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new_with_codex_for_test(
        database: Database,
        codex: CodexBindingRegistration,
    ) -> Result<Self, StoreError> {
        Self::new_with_registry_for_test(database, Arc::new(BindingRegistry::with_codex(codex)))
    }

    #[cfg(test)]
    pub(crate) fn new_with_registry_publisher_for_test(
        database: Database,
        registry: Arc<BindingRegistry>,
        publisher: Arc<dyn sage_acp_runtime::ProjectionPublisher>,
    ) -> Result<Self, StoreError> {
        let (_supervisor, delegation) =
            crate::delegation::supervisor::DelegationSupervisor::new(database.clone(), None, None);
        Self::build(
            database,
            publisher,
            None,
            delegation,
            ServiceConfiguration {
                registry,
                host_config: ServiceHostConfig::default(),
                #[cfg(all(windows, feature = "fixture"))]
                characterization: None,
            },
        )
    }

    #[cfg(all(windows, feature = "fixture"))]
    pub fn new_with_characterization_sink(
        database: Database,
        sink: Arc<dyn NotificationSink>,
        binding: CharacterizationBinding,
        registry: Arc<BindingRegistry>,
        host_config: ServiceHostConfig,
    ) -> Result<Self, StoreError> {
        let (supervisor, delegation) =
            crate::delegation::supervisor::DelegationSupervisor::new(database.clone(), None, None);
        sage_core::rt::spawn(supervisor.run());
        let observed = Arc::new(crate::delegation::observer::DelegationObserver::new(
            sink,
            delegation.clone(),
        ));
        let notifier = Arc::new(ProjectionNotifier::start_with(
            observed,
            sage_core::rt::spawn,
        ));
        Self::build(
            database,
            notifier.clone(),
            Some(notifier),
            delegation,
            ServiceConfiguration {
                registry,
                host_config,
                characterization: Some(binding),
            },
        )
    }

    #[cfg(all(any(test, feature = "test-support"), windows, feature = "fixture"))]
    pub fn new_characterization_for_test(
        database: Database,
        binding: CharacterizationBinding,
        registry: Arc<BindingRegistry>,
    ) -> Result<Self, StoreError> {
        let (_supervisor, delegation) =
            crate::delegation::supervisor::DelegationSupervisor::new(database.clone(), None, None);
        Self::build(
            database,
            Arc::new(sage_acp_runtime::ProjectionMailbox::default()),
            None,
            delegation,
            ServiceConfiguration {
                registry,
                host_config: ServiceHostConfig::default(),
                characterization: Some(binding),
            },
        )
    }
}
