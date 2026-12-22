//! Live sandboxed HTML artifact preview: an ephemeral loopback server plus a locked-down
//! `BrowserPane`. The host pane owns it while the artifact is in Preview and drops it on leave,
//! which stops the server and releases the sandbox browser (zero idle RAM). Finished page text
//! selections reach the host through `on_selection` for Copy / Comment / Ask (`PR-06c`).
//! While Chromium boots on re-open (`EngineSurface::BlankPage` only), a cached thumbnail paints
//! immediately (O(1) cached `card_thumb` fallback while full-res JPEG decodes off-thread) and
//! clears on frame 1 or any error/idle transition.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, ImageSource, IntoElement, ObjectFit, ParentElement as _,
    RenderImage, Styled as _, Subscription, Task, Window, div, img, prelude::*, px,
};
use gpui_component::v_flex;

pub use super::html_sandbox::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, MAX_HTML_BYTES, SANDBOX_HTTP_CSP, SANDBOX_META_CSP,
    inject_sandbox_csp_with_theme, sage_theme_tokens_css, validate_html_artifact,
};
use super::html_thumb_cache::{HtmlThumbKey, decode_jpeg_render_image};
use crate::browser::{BrowserPane, SandboxAnnotationMark, SandboxSelectionHandler};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Returns `true` only while the sandbox is booting (`BlankPage`) and has a cached thumbnail,
/// never masking `Error`, `Idle`, or `Live` surfaces (`A1`).
pub const fn should_show_boot_placeholder(is_booting: bool, has_placeholder: bool) -> bool {
    is_booting && has_placeholder
}

/// A running sandboxed preview of one HTML artifact revision.
pub struct HtmlLivePreview {
    browser: Entity<BrowserPane>,
    _server: EphemeralHtmlServer,
    marks_key: u64,
    thumb_key: HtmlThumbKey,
    placeholder_thumb: Option<Arc<RenderImage>>,
    placeholder_owned: bool,
    captured_theme_dark: Option<bool>,
    _placeholder_task: Option<Task<()>>,
    _browser_sub: Subscription,
}

impl HtmlLivePreview {
    /// Validates `source`, serves it with the sandbox CSP and active Light/Dark `--sage-*` CSS
    /// tokens on loopback, and loads it in a fresh artifact-sandbox `BrowserPane` (no autofill,
    /// navigation, or outbound requests) that reports selections and mark clicks to `on_selection`.
    #[expect(
        clippy::too_many_arguments,
        reason = "sandbox startup wires source, marks, thumb key, host callbacks, and GPUI context"
    )]
    pub fn start(
        source: &str,
        initial_marks: Vec<SandboxAnnotationMark>,
        initial_marks_key: u64,
        thumb_key: HtmlThumbKey,
        state: Entity<WorkbenchState>,
        on_selection: SandboxSelectionHandler,
        on_browser_update: impl Fn(&mut App) + 'static,
        on_placeholder_decoded: impl Fn(Arc<RenderImage>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self, String> {
        validate_html_artifact(source)?;
        let dark = state.read(cx).palette().is_dark;
        let (cached_jpeg, fallback_thumb) = state.update(cx, |s, _| {
            let jpeg = s
                .html_thumb_cache
                .get_jpeg(&thumb_key)
                .map(|(bytes, _)| bytes);
            let card = s.html_thumb_cache.card_thumb(&thumb_key);
            (jpeg, card)
        });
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
        let placeholder_task = cached_jpeg.map(|bytes| {
            let svg = cx.svg_renderer();
            cx.spawn(async move |cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move { decode_jpeg_render_image(&bytes, svg) })
                    .await;
                if let Some(img) = decoded {
                    cx.update(|cx| on_placeholder_decoded(img, cx));
                }
            })
        });
        let browser_sub = cx.observe(&browser, move |b, cx| {
            if !b.read(cx).is_surface_booting() {
                on_browser_update(cx);
            }
        });
        Ok(Self {
            browser,
            _server: server,
            marks_key: initial_marks_key,
            thumb_key,
            placeholder_thumb: fallback_thumb,
            placeholder_owned: false,
            captured_theme_dark: None,
            _placeholder_task: placeholder_task,
            _browser_sub: browser_sub,
        })
    }

    pub const fn marks_key(&self) -> u64 {
        self.marks_key
    }

    pub fn thumb_key(&self) -> &HtmlThumbKey {
        &self.thumb_key
    }

    pub fn is_surface_live(&self, cx: &App) -> bool {
        self.browser.read(cx).is_surface_live()
    }

    pub fn is_surface_booting(&self, cx: &App) -> bool {
        self.browser.read(cx).is_surface_booting()
    }

    pub fn latest_frame_meta(&self, cx: &App) -> Option<(bool, bool)> {
        self.browser.read(cx).latest_frame_meta()
    }

    pub fn latest_frame_jpeg(&self, cx: &App) -> Option<(Arc<[u8]>, u32, u32, bool)> {
        self.browser.read(cx).latest_frame_jpeg()
    }

    pub const fn captured_theme_dark(&self) -> Option<bool> {
        self.captured_theme_dark
    }

    pub fn set_captured_theme_dark(&mut self, dark: bool) {
        self.captured_theme_dark = Some(dark);
    }

    /// Attaches an off-thread decoded full-res boot placeholder if still booting; otherwise frees
    /// the GPU texture immediately (`A7`).
    pub fn accept_decoded_placeholder(&mut self, img: Arc<RenderImage>, cx: &mut App) -> bool {
        self._placeholder_task = None;
        if !self.is_surface_booting(cx) {
            crate::editor::image_tab::drop_render_image(img, cx);
            return false;
        }
        self.clear_placeholder_thumb(cx);
        self.placeholder_thumb = Some(img);
        self.placeholder_owned = true;
        true
    }

    /// Drops the boot placeholder (freeing its GPU texture only if owned, never evicting a shared
    /// `HtmlThumbCache::card_thumb` sprite). Returns `true` if a placeholder was removed.
    pub fn clear_placeholder_thumb(&mut self, cx: &mut App) -> bool {
        self._placeholder_task = None;
        let Some(img) = self.placeholder_thumb.take() else {
            return false;
        };
        if std::mem::take(&mut self.placeholder_owned) {
            crate::editor::image_tab::drop_render_image(img, cx);
        }
        true
    }

    /// Updates persistent annotation marks in the live sandboxed DOM without reloading Chromium.
    pub fn sync_marks(&mut self, marks: Vec<SandboxAnnotationMark>, marks_key: u64, cx: &mut App) {
        if self.marks_key != marks_key {
            self.marks_key = marks_key;
            self.browser.update(cx, |b, _| b.sync_sandbox_marks(marks));
        }
    }
}

/// Renders the full-height, edge-to-edge live preview (with cached boot placeholder strictly during
/// `EngineSurface::BlankPage` startup), or why the sandbox refused the HTML.
pub fn render_html_preview(
    id: &str,
    live: Result<&HtmlLivePreview, &str>,
    p: &SagePalette,
    cx: &App,
) -> AnyElement {
    let selector = format!("{id}-html-live");
    match live {
        Ok(preview) => {
            let show_placeholder = should_show_boot_placeholder(
                preview.is_surface_booting(cx),
                preview.placeholder_thumb.is_some(),
            );
            let placeholder = show_placeholder
                .then(|| preview.placeholder_thumb.as_ref().map(Arc::clone))
                .flatten();
            let ph_selector = format!("{selector}-thumb-placeholder");
            div()
                .debug_selector(move || selector)
                .relative()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(preview.browser.clone())
                .when_some(placeholder, |d, thumb| {
                    d.child(
                        div()
                            .debug_selector(move || ph_selector)
                            .absolute()
                            .inset_0()
                            .bg(p.window)
                            .occlude()
                            .child(
                                img(ImageSource::Render(thumb))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(2.0))
                                    .bg(p.accent),
                            ),
                    )
                })
                .into_any_element()
        }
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
