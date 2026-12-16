//! BP-7 security contract: agent CDP allowlist never exposes cookie-reading methods.

use std::sync::Arc;

use sage_browser::{
    BrowserAuthority, BrowserCapabilityDispatch, BrowserCommand, BrowserDispatchPermit,
    BrowserFailure, BrowserPermissionChoice, BrowserPermissionGate, BrowserRequest, BrowserScope,
    CdpAuditEntry, DeveloperModePolicy, PendingBrowserResult, allowed_methods, dispatch,
};
use serde_json::Map;

struct AllowAllDevPolicy;
impl DeveloperModePolicy for AllowAllDevPolicy {
    fn enabled(&self) -> bool {
        true
    }
    fn granted(&self, _session: &str, _origin: &str) -> bool {
        true
    }
    fn grant(&self, _session: &str, _origin: &str) -> bool {
        true
    }
    fn audit(&self, _entry: CdpAuditEntry) -> bool {
        true
    }
}

struct PanicIfDispatched;
impl BrowserCapabilityDispatch for PanicIfDispatched {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        _permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        panic!("forbidden CDP command must never reach dispatch: {request:?}")
    }
}

#[test]
fn bp7_agent_cdp_allowlist_denies_cookie_methods() {
    let allowed = allowed_methods();
    let scope = BrowserScope {
        session_id: "sess-bp7".to_owned(),
        tab_id: 1,
    };
    let authority =
        BrowserAuthority::attached(scope.clone(), "https://example.com", 1).expect("attached");
    let mut gate = BrowserPermissionGate::new(
        PanicIfDispatched,
        |_: &_| BrowserPermissionChoice::AllowDeveloperMode,
        authority,
    )
    .with_developer_mode(Arc::new(AllowAllDevPolicy));

    for forbidden in [
        "Network.getCookies",
        "Network.getAllCookies",
        "Storage.getCookies",
    ] {
        assert!(
            !allowed.contains(&forbidden),
            "BP-7: {forbidden} must never appear in developer::ALLOWED"
        );
        let req = BrowserRequest {
            scope: scope.clone(),
            command: BrowserCommand::Cdp {
                method: forbidden.to_owned(),
                params: Map::new(),
            },
        };
        assert_eq!(
            dispatch(&mut gate, req),
            Err(BrowserFailure::Denied),
            "BP-7: agent CDP gate must deny {forbidden}"
        );
    }

    // P3-12: Runtime.evaluate must also reject expressions reading document.cookie or cookieStore.
    for expr in [
        "document.cookie",
        "window['document']['cookie']",
        "cookieStore.getAll()",
    ] {
        let mut params = Map::new();
        params.insert("expression".into(), serde_json::json!(expr));
        let req = BrowserRequest {
            scope: scope.clone(),
            command: BrowserCommand::Cdp {
                method: "Runtime.evaluate".to_owned(),
                params,
            },
        };
        assert_eq!(
            dispatch(&mut gate, req),
            Err(BrowserFailure::Denied),
            "P3-12: Runtime.evaluate must deny cookie access expression {expr}"
        );
    }
}
