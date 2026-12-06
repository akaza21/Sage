use sage_domain::harness::{HarnessDefinition, MAX_UPDATE_UNLOCKS};

use super::{catalog_definition::safe_display_version, published_releases::PublishedReleases};
use sage_acp_core::harness_discovery::KnownHarnessSpec;
use sage_acp_core::{command_list::placement::KnownCommandTable, release_version::ReleaseVersion};
use sage_acp_service::service::registry::BindingRegistry;

pub(super) fn annotate(
    definition: &mut HarnessDefinition,
    spec: Option<&KnownHarnessSpec>,
    published: &PublishedReleases,
    _registry: &BindingRegistry,
) {
    definition.latest_version = published
        .latest_for(&definition.id)
        .as_deref()
        .and_then(safe_display_version);
    definition.update = published
        .update_for(&definition.id, definition.version.as_deref())
        .filter(|update| definition.latest_version.as_ref() == Some(&update.latest_version));
    if let (Some(update), Some(known_commands)) = (
        definition.update.as_mut(),
        spec.and_then(|spec| crate::harness_discovery::known_commands(spec.id)),
    ) {
        update.unlocks = unlocks(
            known_commands(),
            definition.version.as_deref(),
            &update.latest_version,
        );
    }
}

fn unlocks(table: &KnownCommandTable, installed: Option<&str>, latest: &str) -> Vec<String> {
    let (Some(installed), Some(latest)) = (
        installed.and_then(ReleaseVersion::parse),
        ReleaseVersion::parse(latest),
    ) else {
        return Vec::new();
    };
    table
        .introduced_between(&installed, &latest)
        .take(MAX_UPDATE_UNLOCKS)
        .map(Into::into)
        .collect()
}
