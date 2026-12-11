mod annotate;
mod attachment;
mod bounds;
mod browsing_history;
mod contract;
mod developer;
mod device;
mod devtools;
mod downloads;
mod element;
mod error;
mod favicon;
mod history;
mod mcp;
mod navigation;
mod passwords;
mod pause;
mod permission;
mod pinned_error;
mod popup_settle;
mod redact;
mod site_permissions;
mod teardown;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod visibility;

pub(crate) use bounds::{admit_capture_pixels, admit_screenshot};
#[cfg(test)]
pub(crate) use contract::dispatch_json;
pub use contract::{
    BrowserAction, BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest,
    BrowserResponse, BrowserResult, BrowserScope, ConsoleEntry, ElementHandle, FillSecret,
    NetworkEntry, SnapshotNode, ViewportRegion, WaitCondition, dispatch,
};
pub(crate) use contract::{validate_request, validate_result};
pub use error::{
    AttachmentError, BrowsingHistoryError, DeviceAdmitError, DownloadError, ElementError,
    NavigationError, PageCaptureError, PopupSettleError, SitePermissionError,
    SitePermissionStoreError, TeardownError,
};
pub use pinned_error::PinnedAppCallError;
pub use redact::redact_console;
pub(crate) use redact::{redact_url, safe_page_text};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::fake::FakeBrowserCapability;

#[cfg(test)]
mod tests;

pub fn valid_page_context_tab_id(tab_id: &str) -> bool {
    tab_id.len() <= 64
        && tab_id
            .strip_prefix("browser-")
            .and_then(|digits| digits.parse::<u64>().ok())
            .is_some_and(|number| number > 0 && tab_id == format!("browser-{number}"))
}

pub use annotate::Frame as AnnotateFrame;
pub use attachment::control::AgentControl;
pub use attachment::developer::command::DeveloperCommand;
pub use attachment::popup::AgentAction;
pub use attachment::resources::developer::DeveloperScope;
pub use attachment::resources::{DiagnosticOperation, DiagnosticScope};
pub use attachment::types::MAX_AGENT_TABS_PER_SESSION;
pub use attachment::{AgentSweepClaim, AttachmentLease, BrowserAttachments};
pub use browsing_history::{BrowsingHistory, FILE_NAME as BROWSING_HISTORY_FILE_NAME};
pub use developer::screenshot::{CaptureClip, ScreenshotCapture};
pub use developer::switch::{switch_generation, switch_is_current, with_switch_change};
pub use developer::{
    CdpAuditEntry, CdpAuditOutcome, DeveloperModePolicy, allowed_methods, release_params,
    releases_on_completion,
};
pub use device::UNAVAILABLE_REASON;
#[cfg(any(windows, test, unix))]
pub use device::emulation::{Left, apply_with};
pub use device::{
    DeviceEmulation, DeviceFailure, DeviceHeld, DeviceRequest, RESPONSIVE, TabDevice,
    admit as admit_device, held_after as device_held_after,
    unavailable_reason as device_unavailable_reason,
};
pub use devtools::capability::{DevtoolsCapability, DevtoolsPort, PageSnapshot};
#[cfg(any(test, feature = "test-support"))]
pub use devtools::cdp_lane;
pub use devtools::cdp_port::evaluate::Serializer;
pub use devtools::cdp_port::highlight::clear as clear_highlight;
pub use devtools::cdp_port::inspect::{
    HIDE_OUTLINE, box_bounds, box_model_params, hovered_node, inspect_params, quads_bounds,
    shifted_outline_params,
};
pub use devtools::cdp_port::oopif::{content_origin, oopif_chain};
pub use devtools::cdp_port::outcome::{dispatch_disconnected_failure, dispatch_timeout_failure};
pub use devtools::cdp_port::page_context::{CapturedPageContext, capture_page_context};
pub use devtools::cdp_port::select::{PickedNode, inspected_node};
pub use devtools::cdp_port::{CdpPort, release_developer_objects};
pub use devtools::diagnostics::DiagnosticRings;
pub use devtools::events::{
    Subscription, SubscriptionLease, SubscriptionTable, ingest as ingest_cdp_event,
};
pub use devtools::lanes::AttachmentLanes;
pub use devtools::snapshot::{DocumentStamp, NativeNode};
pub use devtools::transport::{
    CdpTransport, OopifSession, Settled as TransportSettled, admit_request as admit_cdp_request,
};
pub use downloads::close::{cancel_after_native, cancel_tab_after_native};
pub use downloads::folder::file_types::{is_dangerous, is_dangerous_mime};
pub use downloads::folder::{
    Claimed as ClaimedDownloadFolder, Plan as DownloadPlan,
    admit_folder_before as admit_download_folder_before, plan_before as plan_download_before,
    sanitize_file_name,
};
#[cfg(any(test, feature = "test-support"))]
pub use downloads::folder::{
    admit_folder as admit_download_folder, folder_of_choice, plan as plan_download,
    unique_destination,
};
#[cfg(any(test, feature = "test-support"))]
pub use downloads::io::test_deadline as download_test_deadline;
pub use downloads::io::{
    Deadline as DownloadDeadline, Destination as DownloadDestination, Executor as DownloadExecutor,
    acquire as acquire_download_io, executor as download_executor,
};
pub use downloads::placeholder::Placeholder as DownloadPlaceholder;
pub use downloads::reservation::Reservation;
#[cfg(any(test, feature = "test-support"))]
pub use downloads::worker::flush as flush_downloads;
pub use downloads::worker::submit as submit_download;
pub use downloads::{DownloadRegistry, DownloadView, MAX_ACTIVE_DOWNLOADS, NavigationProvenance};
pub use element::{
    BrowserElement, ElementBox, PageElement, Picked as PickedElement, Rect as ElementRect,
    Viewport as ElementViewport, confirm as confirm_element, pick as pick_element,
    redacted as redacted_element, render_prompt as render_element_prompt,
};
pub use favicon::MAX_FAVICON_BYTES;
pub use history::{BrowserHistory, HistoryFinish, MAX_BROWSER_HISTORY};
#[cfg(all(windows, any(test, feature = "test-support"), debug_assertions))]
pub use mcp::transport::windows::connect_for_test;
#[cfg(windows)]
pub use mcp::transport::windows::{BrowserMcpPipeHost, run_stdio_helper_if_requested};
pub use mcp::transport::{BrowserMcpSessionState, MessagePipe, relay_stdio};
pub use mcp::{BrowserMcpError, BrowserMcpServer, BrowserMcpToken, BrowserOperationObserver};
pub use navigation::TabNavigation;
pub use navigation::outcome::{
    Completion as NavigationCompletion, Settled as NavigationSettled, WEB_ERROR_OPERATION_CANCELED,
    WEB_ERROR_UNKNOWN,
};
#[cfg(not(windows))]
pub use passwords::clipboard::clear_due as clipboard_clear_due;
#[cfg(windows)]
pub use passwords::clipboard::copy_concealed_for_hwnd;
#[cfg(windows)]
pub use passwords::clipboard::windows::clear_due as clipboard_clear_due;
#[cfg(windows)]
pub use passwords::clipboard::windows::copy_concealed;
pub use passwords::clipboard::{
    CLEAR_AFTER as CLIPBOARD_CLEAR_AFTER, CopiedText, PendingClear as PendingClipboardClear,
    expire as expire_clipboard, report_failure as report_clipboard_failure,
};
pub use passwords::confirm::confirm_user_for_hwnd;
pub use passwords::secret::Secret as PasswordSecret;
pub use passwords::state::{ImportRun, PasswordsOverview, PasswordsState};
pub use passwords::store::{CredentialPage, CredentialSummary, MergeCounts};
pub use passwords::{
    BwListItem, BwLogin, BwUri, OpFieldValue, OpListItem, OpUrl, RbwRawData, RbwRawItem,
    RbwUriEntry, VaultError, VaultResult,
};
pub use pause::{HAND_BACK_WAIT, POLL as PAUSE_POLL, PauseSignals, paused, run_with_pause};
pub use permission::{
    BrowserAuthority, BrowserCapabilityDispatch, BrowserDispatchPermit, BrowserPermissionChoice,
    BrowserPermissionDecider, BrowserPermissionGate, BrowserPermissionPrompt, PendingBrowserResult,
};
pub use popup_settle::{NewWindowRequest, Settlement as PopupSettlement, settle as settle_popup};
pub use site_permissions::{
    Decision as SitePermissionDecision, MAX_SITE_ORIGIN_BYTES, MAX_SITE_PERMISSIONS,
    PermissionDecisionView, PermissionKind, PermissionPrompt, PermissionSnapshot,
    RequestOutcome as SitePermissionRequestOutcome, SitePermissionStore, SitePermissions,
    site_origin,
};
pub use teardown::{MAX_BROWSER_TABS, TeardownQuarantine, UNCERTAIN_CLOSE_PREFIX};
pub use visibility::PageVisibility;
