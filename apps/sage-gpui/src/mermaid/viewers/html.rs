//! Live sandboxed HTML artifact preview: an ephemeral loopback server plus a locked-down
//! `BrowserPane`. The host pane owns it while the artifact is in Preview and drops it on leave,
//! which stops the server and releases the sandbox browser (zero idle RAM). Finished page text
//! selections reach the host through `on_selection` for Copy / Comment / Ask (`PR-06c`).

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, Styled as _, Window, div,
    prelude::*, px,
};
use gpui_component::v_flex;

pub use super::html_sandbox::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, MAX_HTML_BYTES, SANDBOX_HTTP_CSP, SANDBOX_META_CSP,
    inject_sandbox_csp_with_theme, sage_theme_tokens_css, validate_html_artifact,
};
use crate::browser::{BrowserPane, SandboxAnnotationMark, SandboxSelectionHandler};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// A running sandboxed preview of one HTML artifact revision.
pub struct HtmlLivePreview {
    browser: Entity<BrowserPane>,
    _server: EphemeralHtmlServer,
    marks_key: u64,
}

impl HtmlLivePreview {
    /// Validates `source`, serves it with the sandbox CSP and active Light/Dark `--sage-*` CSS
    /// tokens on loopback, and loads it in a fresh artifact-sandbox `BrowserPane` (no autofill,
    /// navigation, or outbound requests) that reports selections and mark clicks to `on_selection`.
    pub fn start(
        source: &str,
        initial_marks: Vec<SandboxAnnotationMark>,
        initial_marks_key: u64,
        state: Entity<WorkbenchState>,
        on_selection: SandboxSelectionHandler,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self, String> {
        validate_html_artifact(source)?;
        let dark = state.read(cx).palette().is_dark;
        let server = EphemeralHtmlServer::start(inject_sandbox_csp_with_theme(source, dark))?;
        let (url, token) = (server.url.clone(), server.auth_token.clone());
        let browser =
            cx.new(|cx| BrowserPane::new_artifact_sandbox(state, url.clone(), token, window, cx));
        browser.update(cx, |b, cx| {
            b.set_sandbox_selection_handler(on_selection);
            b.load_url(url, window, cx);
            if initial_marks_key != 0 {
                b.sync_sandbox_marks(initial_marks);
            }
        });
        Ok(Self {
            browser,
            _server: server,
            marks_key: initial_marks_key,
        })
    }

    /// Last synced mark-set fingerprint (`0` when empty), used by the host pane to skip rebuilding
    /// or cloning mark lists on steady-state repaints.
    pub const fn marks_key(&self) -> u64 {
        self.marks_key
    }

    /// Updates persistent annotation marks in the live sandboxed DOM without reloading Chromium.
    pub fn sync_marks(&mut self, marks: Vec<SandboxAnnotationMark>, marks_key: u64, cx: &mut App) {
        if self.marks_key != marks_key {
            self.marks_key = marks_key;
            self.browser.update(cx, |b, _| b.sync_sandbox_marks(marks));
        }
    }
}

/// Renders the full-height, edge-to-edge live preview, or why the sandbox refused the HTML.
pub fn render_html_preview(
    id: &str,
    live: Result<&HtmlLivePreview, &str>,
    p: &SagePalette,
) -> AnyElement {
    let selector = format!("{id}-html-live");
    match live {
        Ok(preview) => div()
            .debug_selector(move || selector)
            .flex_1()
            .min_h_0()
            .size_full()
            .child(preview.browser.clone())
            .into_any_element(),
        Err(reason) => v_flex()
            .w_full()
            .p(px(14.0))
            .gap(px(6.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.danger)
                    .child("Sandboxed HTML Preview Blocked"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child(reason.to_owned()),
            )
            .into_any_element(),
    }
}
