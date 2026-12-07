use sage_browser::developer::{CdpAuditEntry, CdpAuditOutcome};
use sage_browser::site_permissions::{Decision, PermissionKind, SitePermissionStore};
use sage_core::error::AppResult;
use sage_workbench_store::settings_store::CdpAuditRecord;

pub(crate) use sage_workbench_store::settings_store::SettingsStore;

pub(crate) trait BrowserDeveloperSettings {
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows build uses it")
    )]
    fn record_cdp_audit(&self, entry: &CdpAuditEntry, at_ms: i64) -> AppResult<()>;
}

impl BrowserDeveloperSettings for SettingsStore {
    fn record_cdp_audit(&self, entry: &CdpAuditEntry, at_ms: i64) -> AppResult<()> {
        let record = CdpAuditRecord {
            session_id: &entry.session_id,
            tab_id: entry.tab_id,
            origin: &entry.origin,
            method: &entry.method,
            params_bytes: entry.params.len(),
            result_bytes: entry.result_bytes,
            outcome: entry.outcome.as_str(),
            is_grant_event: matches!(
                entry.outcome,
                CdpAuditOutcome::Granted | CdpAuditOutcome::Revoked
            ),
        };
        self.record_cdp_audit_record(&record, at_ms)
    }
}

fn kind_text(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => "camera",
        PermissionKind::Microphone => "microphone",
        PermissionKind::Geolocation => "geolocation",
        PermissionKind::Notifications => "notifications",
        PermissionKind::ClipboardRead => "clipboardRead",
    }
}

fn kind_from_text(text: &str) -> Option<PermissionKind> {
    Some(match text {
        "camera" => PermissionKind::Camera,
        "microphone" => PermissionKind::Microphone,
        "geolocation" => PermissionKind::Geolocation,
        "notifications" => PermissionKind::Notifications,
        "clipboardRead" => PermissionKind::ClipboardRead,
        _ => return None,
    })
}

fn decision_text(decision: Decision) -> &'static str {
    match decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
    }
}

fn decision_from_text(text: &str) -> Option<Decision> {
    match text {
        "allow" => Some(Decision::Allow),
        "deny" => Some(Decision::Deny),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SettingsSitePermissions(pub(crate) SettingsStore);

pub(crate) trait BrowserSitePermissionsStore {
    fn browser_site_permissions(&self) -> AppResult<Vec<(String, PermissionKind, Decision)>>;
    fn put_browser_site_permission(
        &self,
        origin: &str,
        kind: PermissionKind,
        decision: Decision,
    ) -> AppResult<()>;
    #[cfg(test)]
    fn delete_browser_site_permission(&self, origin: &str, kind: PermissionKind)
    -> AppResult<bool>;
}

impl BrowserSitePermissionsStore for SettingsStore {
    fn browser_site_permissions(&self) -> AppResult<Vec<(String, PermissionKind, Decision)>> {
        Ok(self
            .browser_site_permissions_raw()?
            .into_iter()
            .filter_map(|(origin, kind, decision)| {
                Some((
                    origin,
                    kind_from_text(&kind)?,
                    decision_from_text(&decision)?,
                ))
            })
            .collect())
    }

    fn put_browser_site_permission(
        &self,
        origin: &str,
        kind: PermissionKind,
        decision: Decision,
    ) -> AppResult<()> {
        self.put_browser_site_permission_raw(origin, kind_text(kind), decision_text(decision))
    }

    #[cfg(test)]
    fn delete_browser_site_permission(
        &self,
        origin: &str,
        kind: PermissionKind,
    ) -> AppResult<bool> {
        self.delete_browser_site_permission_raw(origin, kind_text(kind))
    }
}

impl SitePermissionStore for SettingsSitePermissions {
    fn saved(&self) -> Result<Vec<(String, PermissionKind, Decision)>, String> {
        self.0
            .browser_site_permissions()
            .map_err(|error| error.to_string())
    }

    fn put(&self, origin: &str, kind: PermissionKind, decision: Decision) -> Result<(), String> {
        self.0
            .put_browser_site_permission(origin, kind, decision)
            .map_err(|error| error.to_string())
    }

    fn delete(&self, origin: &str, kind: PermissionKind) -> Result<(), String> {
        self.0
            .delete_browser_site_permission_raw(origin, kind_text(kind))
            .map(drop)
            .map_err(|error| error.to_string())
    }

    fn clear(&self) -> Result<(), String> {
        self.0
            .clear_browser_site_permissions()
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod browser_adapter_tests {
    #[test]
    fn browser_store_constants_match_sage_browser() {
        assert_eq!(
            sage_workbench_store::settings_store::ALLOWED_CDP_METHODS,
            sage_browser::developer::allowed_methods().as_slice()
        );
        assert_eq!(
            sage_workbench_store::settings_store::MAX_SITE_PERMISSIONS,
            sage_browser::site_permissions::MAX_SITE_PERMISSIONS
        );
        assert_eq!(
            sage_workbench_store::settings_store::MAX_SITE_ORIGIN_BYTES,
            sage_browser::site_permissions::MAX_SITE_ORIGIN_BYTES
        );
    }
}

#[cfg(test)]
#[path = "settings_store/browser_site_permissions_tests.rs"]
mod browser_site_permissions_tests;
