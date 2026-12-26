//! Catalog entries for the user-defined ACP agents in Settings. An agent is
//! listed while it exists: available when its executable was admitted,
//! unavailable (with a reason) when it was not. A removed agent's id is
//! never listed again, so its chats show the harness as unavailable.

use sage_domain::harness::{HarnessDefinition, HarnessInstallState};

use crate::{
    HarnessCatalog,
    catalog_definition::{CuratedProtocol, definition},
};

const DESCRIPTION: &str = "Your ACP agent, launched directly from the executable set in Settings.";

impl HarnessCatalog {
    pub(crate) fn custom_acp_definitions(&self) -> Vec<HarnessDefinition> {
        let mut entries: Vec<_> = self
            .registry
            .custom_acp_registrations()
            .iter()
            .filter_map(|registration| {
                let id = registration.agent_id()?;
                let name = registration.display_name()?;
                let state = self.custom_acp_install_state(&id)?;
                Some(definition(
                    &id,
                    &name,
                    DESCRIPTION,
                    state.as_str(),
                    "custom",
                    CuratedProtocol::acp(Some(&id)),
                ))
            })
            .collect();
        // Oldest first, as Settings lists them.
        entries.sort_by_key(|entry| sage_acp_core::custom_acp_number(&entry.id));
        entries
    }

    /// `None` when no agent has this id, so the catalog omits it.
    pub(crate) fn custom_acp_install_state(&self, id: &str) -> Option<HarnessInstallState> {
        let registration = self.registry.custom_acp(id)?;
        registration.display_name()?;
        Some(if registration.admitted().is_some() {
            HarnessInstallState::Available
        } else {
            HarnessInstallState::Unavailable
        })
    }
}
