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
        "Network.setCookie",
        "Storage.getCookies",
        "Storage.clearCookies",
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
}

#[test]
fn bp8_download_folder_refuses_unc_and_registry_enforces_caps() {
    use std::path::Path;
    use std::time::Duration;

    use sage_browser::{
        DownloadDeadline, DownloadRegistry, MAX_ACTIVE_DOWNLOADS, MAX_DOWNLOADS,
        NavigationProvenance, admit_download_folder_before, is_dangerous, is_unc_download_path,
        sanitize_file_name,
    };

    let deadline = DownloadDeadline::after(Duration::from_secs(3));
    for bad in [
        r"\\fileserver\share\downloads",
        "//fileserver/share/downloads",
        r"\\?\UNC\fileserver\share\downloads",
        "relative/downloads",
    ] {
        assert!(
            admit_download_folder_before(Path::new(bad), deadline).is_none(),
            "BP-8: must refuse non-local/UNC folder {bad}"
        );
    }
    assert!(is_unc_download_path(Path::new(r"\\host\share\a")));
    let local = std::env::temp_dir().join(format!("sage-bp8-folder-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&local);
    assert!(admit_download_folder_before(&local, deadline).is_some());
    assert_eq!(sanitize_file_name("../../evil name.txt"), "evil name.txt");
    assert!(is_dangerous("installer.exe") && !is_dangerous("notes.txt"));

    let mut reg = DownloadRegistry::default();
    reg.set_provenance("t1", NavigationProvenance::User);
    for i in 0..MAX_ACTIVE_DOWNLOADS {
        reg.begin("t1", "https://example.com/a", &format!("f{i}.txt"))
            .expect("within active cap");
    }
    assert!(
        reg.begin("t1", "https://example.com/a", "overflow.txt")
            .is_err(),
        "BP-8: 9th concurrent download must be rejected"
    );
    let first_id = *reg.entries.keys().next().unwrap();
    assert!(reg.settle(first_id, "completed"));
    assert!(reg.remove_finished(first_id));
    for i in 0..(MAX_DOWNLOADS + 4) {
        let id = reg
            .begin("t1", "https://example.com/a", &format!("done{i}.txt"))
            .expect("settled frees active slot");
        assert!(reg.settle(id, "completed"));
    }
    assert!(reg.entries.len() <= MAX_DOWNLOADS);
    assert!(!reg.clear_finished().is_empty());
    let _ = std::fs::remove_dir_all(&local);
}
