use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ALWAYS_ALLOW_SCOPES_MAX, AlwaysAllowScope},
};

const FILE_CHANGE: &str = "item/fileChange/requestApproval";
const SESSION_ID: &str = "session";
pub(super) const SESSION_DECISION: &str = "acceptForSession";

pub(crate) fn scopes(
    method: &str,
    offered: bool,
) -> BoundedVec<AlwaysAllowScope, ALWAYS_ALLOW_SCOPES_MAX> {
    let label = if method == FILE_CHANGE {
        "Yes, and don't ask again for these files this session"
    } else {
        "Yes, and don't ask again for this command this session"
    };
    let scope = offered.then(|| {
        Some(AlwaysAllowScope {
            id: SafeText::new("alwaysScopeId", SESSION_ID).ok()?,
            label: SafeText::new("alwaysScopeLabel", label).ok()?,
        })
    });
    BoundedVec::new("alwaysAllowScopes", scope.flatten().into_iter().collect()).unwrap_or_default()
}

pub(super) fn names_session(scope: Option<&str>) -> bool {
    scope.is_none_or(|scope| scope == SESSION_ID)
}
