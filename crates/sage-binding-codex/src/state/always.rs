use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ALWAYS_ALLOW_SCOPES_MAX, AlwaysAllowScope},
};

const SESSION_ID: &str = "session";

pub(crate) fn session_scope(method: &str) -> BoundedVec<AlwaysAllowScope, ALWAYS_ALLOW_SCOPES_MAX> {
    let label = match method {
        "item/commandExecution/requestApproval" => {
            "Yes, and don't ask again for this command this session"
        }
        "item/fileChange/requestApproval" => {
            "Yes, and don't ask again for these files this session"
        }
        _ => return BoundedVec::default(),
    };
    let scope = SafeText::new("alwaysScopeId", SESSION_ID)
        .and_then(|id| {
            Ok(AlwaysAllowScope {
                id,
                label: SafeText::new("alwaysScopeLabel", label)?,
            })
        })
        .into_iter()
        .collect();
    BoundedVec::new("alwaysAllowScopes", scope).unwrap_or_default()
}
