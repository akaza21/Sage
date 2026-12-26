use sage_acp_core::ReleaseVersion;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::{HarnessDefinition, HarnessTransport, HarnessUnavailableReason};

fn apply_below_floor_notice(definition: &mut HarnessDefinition, reported: &str) {
    if let Some(minimum) = sage_acp_core::minimum_harness_version(&definition.id)
        && let (Some(found), Some(floor)) = (
            ReleaseVersion::parse(reported),
            ReleaseVersion::parse(minimum),
        )
        && found < floor
    {
        definition.minimum_version = Some(minimum.to_owned());
        definition.unavailable_reason = Some(HarnessUnavailableReason::VersionTooOld);
        definition.description = format!("{} Requires {minimum} or newer.", definition.description);
    }
}

pub(crate) fn annotate_binding(
    definition: &mut HarnessDefinition,
    record: &dyn sage_acp_service::AgentBinding,
) {
    definition.requires_project_root = record.requires_project_root();
    match record.bound_build() {
        Some(bound) => {
            definition.bound_version = safe_display_version(&bound.reported_version);
            definition.characterisation = Some(bound.characterisation);
            definition.account_model_discovery = bound.account_model_discovery;
            definition.access_modes =
                sage_acp_service::bound_access_modes(record.access_policy_binding_id(), &bound);
            if record.refuses_edits() {
                for mode in &mut definition.access_modes {
                    mode.description = match mode.id {
                        SessionAccessMode::WorkspaceWrite => sage_acp_core::CODEX_REFUSES_EDITS,
                        SessionAccessMode::AcceptEdits => sage_acp_core::CODEX_ASKS_FOR_EDITS,
                        SessionAccessMode::Auto => sage_acp_core::CODEX_REVIEWS_EDITS,
                        _ => continue,
                    }
                    .into();
                }
            }
            // H3: surface below-floor builds loudly (e.g. Codex < 0.167.0) instead of silent degrade.
            apply_below_floor_notice(definition, &bound.reported_version);
        }
        None if definition.install_state != "detecting" => {
            definition.unavailable_reason = record.unavailable_reason();
            if let Some(minimum) = record.refused_below() {
                definition.minimum_version = Some(minimum.to_owned());
                definition.description =
                    format!("{} Requires {minimum} or newer.", definition.description);
            } else if let Some(installed) = definition.version.clone() {
                apply_below_floor_notice(definition, &installed);
            }
        }
        None => {}
    }
}

pub(crate) struct CuratedProtocol<'a> {
    transport: HarnessTransport,
    binding_id: Option<&'a str>,
    account_model_discovery: bool,
}

impl<'a> CuratedProtocol<'a> {
    pub(crate) fn account_models(binding_id: &'a str) -> Self {
        Self {
            transport: HarnessTransport::Acp,
            binding_id: Some(binding_id),
            account_model_discovery: true,
        }
    }

    pub(crate) fn acp(binding_id: Option<&'a str>) -> Self {
        Self {
            transport: HarnessTransport::Acp,
            binding_id,
            account_model_discovery: false,
        }
    }

    pub(crate) fn legacy_simulator() -> Self {
        Self {
            transport: HarnessTransport::LegacySimulator,
            binding_id: None,
            account_model_discovery: false,
        }
    }
}

pub(crate) fn definition(
    id: &str,
    name: &str,
    description: &str,
    install_state: &str,
    source: &str,
    protocol: CuratedProtocol<'_>,
) -> HarnessDefinition {
    let definition = HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        install_state: install_state.into(),
        source: source.into(),
        transport: protocol.transport,
        binding_id: protocol.binding_id.map(str::to_owned),
        account_model_discovery: protocol.account_model_discovery,
        access_modes: Vec::new(),
        version: None,
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: None,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    };
    definition
        .validate_transport_contract()
        .expect("curated harness metadata must satisfy its transport contract");
    definition
}

/// Untrusted CLI version prose may contain paths or secrets. Project only a
/// bounded dotted numeric token, never the executable identity or raw output.
pub(crate) fn safe_display_version(version: &str) -> Option<String> {
    version.split_ascii_whitespace().find_map(|token| {
        let token = token.strip_prefix('v').unwrap_or(token);
        if token.len() <= 32 && (2..=4).contains(&numeric_parts(token)) {
            return Some(token.to_owned());
        }
        let (base, prerelease) = token.split_once('-')?;
        (token.len() <= 96
            && numeric_parts(base) == 3
            && (1..=64).contains(&prerelease.len())
            && prerelease
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte)))
        .then(|| token.to_owned())
    })
}

/// How many dotted parts `version` has, or 0 when one is not a short number.
fn numeric_parts(version: &str) -> usize {
    let parts = version.split('.');
    let is_number =
        |part: &str| (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    if parts.clone().all(is_number) {
        parts.count()
    } else {
        0
    }
}
