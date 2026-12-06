use super::*;
use crate::browser::devtools;

pub(crate) struct AttachedTabPort<'a> {
    pub(super) lanes: &'a mut AttachmentLanes<NativeDevtools>,
    pub(super) browser: &'a BrowserState,
    pub(super) lease: AttachmentLease,
}

impl attached::AttachedTabFactory<AppSessionContext> for AttachmentLanes<NativeDevtools> {
    type Port<'a> = AttachedTabPort<'a>;

    fn port<'a>(
        &'a mut self,
        app: &'a AppSessionContext,
        lease: AttachmentLease,
    ) -> Self::Port<'a> {
        AttachedTabPort {
            lanes: self,
            browser: app.0.state::<BrowserState>().inner(),
            lease,
        }
    }
}

impl BrowserCapabilityDispatch for AttachedTabPort<'_> {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        if !permit.is_live() {
            return Err(permit.revoked_failure());
        }
        let generation = self.lease.resource_generation();
        let cdp = matches!(
            request.command,
            sage_acp_service::browser::BrowserCommand::Cdp { .. }
        );
        let operation = if cdp {
            None
        } else {
            Some(self.lease.begin_diagnostic_operation()?)
        };
        let native = self
            .lanes
            .get_or_try_insert(&request.scope, &self.lease, || {
                devtools::for_attachment(
                    self.browser,
                    request.scope.clone(),
                    &self.lease,
                    generation,
                    &permit,
                )
            })?;
        if !cdp {
            devtools::wake_diagnostics(native, &self.lease, &permit)?;
        }
        let pending = if cdp {
            devtools::dispatch_developer(native, request, permit, self.lease.developer_scope())?
        } else {
            devtools::dispatch(native, request, permit)?
        };
        Ok(Box::new(move || {
            let _operation = operation;
            pending()
        }))
    }
}
