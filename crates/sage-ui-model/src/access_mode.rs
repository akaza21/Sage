use sage_acp_core::{AccessDowngrade, resolve_turn_among};
use sage_acp_protocol::{
    access_mode::{AccessModeCapability, SessionAccessMode},
    contract::BoundedVec,
};
use serde::Serialize;

pub const MAX_ACCESS_MODES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessModeViewModel {
    pub effective: Option<SessionAccessMode>,
    pub candidates: BoundedVec<AccessModeCapability, MAX_ACCESS_MODES>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downgrade: Option<AccessDowngrade>,
}

/// Resolves admitted access candidates, effective mode, and any loud
/// `AccessDowngrade` for a single chat session or binding.
pub fn project_access_mode(
    admitted_access_modes: &[AccessModeCapability],
    chosen_chat_access: Option<SessionAccessMode>,
    default_binding_access: Option<SessionAccessMode>,
) -> AccessModeViewModel {
    let resolved = resolve_turn_among(
        admitted_access_modes,
        chosen_chat_access,
        default_binding_access,
    );
    let candidates: Vec<AccessModeCapability> = admitted_access_modes
        .iter()
        .take(MAX_ACCESS_MODES)
        .cloned()
        .collect();
    AccessModeViewModel {
        effective: resolved.map(|r| r.applied),
        candidates: BoundedVec::new("accessCandidates", candidates)
            .expect("candidates capped at MAX_ACCESS_MODES"),
        downgrade: resolved.and_then(|r| r.downgrade),
    }
}
