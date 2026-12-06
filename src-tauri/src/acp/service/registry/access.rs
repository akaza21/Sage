use crate::acp::core::access_policy::{
    Unavailable, admitted_modes, native_access_modes, session_mode, turn_among,
};
use crate::acp::service::registry::BindingRegistry;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};

#[cfg(test)]
pub(crate) fn access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
) -> Vec<AccessModeCapability> {
    starting_access_modes(binding, version, characterised, None)
}

pub(crate) fn starting_access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
    start_mode: Option<&str>,
) -> Vec<AccessModeCapability> {
    let mut modes = binding_access_modes(binding, version, characterised);
    let configured = |mode: &AccessModeCapability| {
        start_mode.is_some()
            && mode.session_mode_id.as_deref() == start_mode
            && mode.id.is_default_eligible()
    };
    if let Some(start) = modes.iter().position(configured) {
        for (index, mode) in modes.iter_mut().enumerate() {
            mode.fallback = index == start;
        }
    }
    modes
}

fn binding_access_modes(
    binding: &str,
    version: &str,
    characterised: bool,
) -> Vec<AccessModeCapability> {
    let pi_bridge = match binding {
        "pi-rpc" => crate::acp::bindings::pi::bridge::install::installed(version).map(drop),
        _ => Err(Unavailable::UnsupportedVersion),
    };
    let characterised = characterised
        && (binding != "codex-app-server"
            || sage_acp_protocol::codex_compatibility::observed_capabilities(version)
                .access_policy);
    admitted_modes(binding, characterised, pi_bridge)
}

#[cfg(test)]
pub(crate) fn effective_mode(
    binding: &str,
    version: &str,
    requested: Option<SessionAccessMode>,
    characterised: bool,
) -> Option<SessionAccessMode> {
    crate::acp::core::access_policy::effective_among(
        &access_modes(binding, version, characterised),
        requested,
    )
}

#[cfg(test)]
pub(crate) fn turn_mode(
    binding: &str,
    version: &str,
    characterised: bool,
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    turn_among(
        &access_modes(binding, version, characterised),
        chat,
        default,
    )
}

pub(crate) fn turn_mode_for_binding(
    registry: &BindingRegistry,
    binding: &str,
    chat: Option<SessionAccessMode>,
    default: Option<SessionAccessMode>,
) -> Option<SessionAccessMode> {
    let record = registry.route(binding).ok()?;
    let bound = record.bound_build()?;
    let admitted = starting_access_modes(
        record.access_policy_binding_id(),
        &bound.reported_version,
        bound.characterisation.runs_tested_features(),
        bound.start_mode,
    );
    turn_among(&admitted, chat, default)
}

pub(crate) fn offers_mode(
    registry: &BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> bool {
    turn_mode_for_binding(registry, binding, Some(mode), None) == Some(mode)
}

pub(crate) fn lists_mode(
    registry: &BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> bool {
    let Ok(record) = registry.route(binding) else {
        return false;
    };
    admitted_modes(record.access_policy_binding_id(), true, Ok(()))
        .iter()
        .any(|entry| entry.id == mode)
}

pub(crate) fn governs_session_modes(registry: &BindingRegistry, binding: &str) -> Option<bool> {
    registry
        .route(binding)
        .ok()
        .map(|record| !native_access_modes(record.access_policy_binding_id()).is_empty())
}

pub(crate) fn session_mode_for_binding(
    registry: &BindingRegistry,
    binding: &str,
    mode: SessionAccessMode,
) -> Option<&'static str> {
    session_mode(
        registry.route(binding).ok()?.access_policy_binding_id(),
        mode,
    )
}
