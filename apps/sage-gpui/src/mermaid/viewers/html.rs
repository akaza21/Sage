use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, ImageSource, IntoElement, ObjectFit, ParentElement as _,
    RenderImage, Styled as _, Subscription, Task, Window, div, img, prelude::*, px,
};
use gpui_component::v_flex;

pub use super::html_sandbox::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, build_sandbox_csp, inject_sandbox_csp_with_options,
    inject_sandbox_csp_with_theme, validate_html_artifact,
};
use super::html_thumb_cache::{HtmlThumbKey, decode_jpeg_render_image};
use crate::browser::{
    BrowserPane, SandboxAnnotationMark, SandboxBridgeEvent, SandboxBridgeHandler,
    SandboxSelectionHandler, theme_bridge_payload, update_bridge_payload,
};
use crate::editor::image_tab::drop_render_image;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};

pub struct HtmlRevisionUpdate<'a> {
    pub source: &'a str,
    pub version: u64,
    pub title: &'a str,
    pub dark: bool,
    pub thumb_key: HtmlThumbKey,
    pub marks: Vec<SandboxAnnotationMark>,
    pub marks_key: u64,
}

pub struct HtmlLivePreview {
    browser: Entity<BrowserPane>,
    server: EphemeralHtmlServer,
    marks_key: u64,
    thumb_key: HtmlThumbKey,
    theme_dark: bool,
    reported_height_px: Option<f32>,
    scroll_offset: (f32, f32),
    awaiting_revision_url: Option<String>,
    placeholder_thumb: Option<Arc<RenderImage>>,
    placeholder_owned: bool,
    captured_theme_dark: Option<bool>,
    _placeholder_task: Option<Task<()>>,
    _browser_sub: Subscription,
}

impl HtmlLivePreview {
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
        on_bridge: SandboxBridgeHandler,
        on_browser_update: impl Fn(&mut App) + 'static,
        on_placeholder_decoded: impl Fn(Arc<RenderImage>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self, String> {
        validate_html_artifact(source)?;
        let dark = state.read(cx).palette().is_dark;
        let (cached_jpeg, placeholder_thumb) = state.update(cx, |state, _| {
            let cache = &mut state.html_thumb_cache;
            (cache.get_jpeg(&thumb_key), cache.card_thumb(&thumb_key))
        });
        let server = EphemeralHtmlServer::start_with_theme(source, dark)?;
        let (url, token) = (server.url.clone(), server.auth_token.clone());
        let browser =
            cx.new(|cx| BrowserPane::new_artifact_sandbox(state, url.clone(), token, window, cx));
        browser.update(cx, |b, cx| {
            b.set_sandbox_selection_handler(on_selection);
            b.set_sandbox_bridge_handler(on_bridge);
            b.load_url(url, window, cx);
            if initial_marks_key != 0 {
                b.sync_sandbox_marks(initial_marks);
            }
        });
        let placeholder_task = cached_jpeg.map(|(bytes, _)| {
            let svg = cx.svg_renderer();
            cx.spawn(async move |cx| {
                let decoded =
                    cx.background_spawn(async move { decode_jpeg_render_image(&bytes, svg) });
                if let Some(image) = decoded.await {
                    cx.update(|cx| on_placeholder_decoded(image, cx));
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
            server,
            marks_key: initial_marks_key,
            thumb_key,
            theme_dark: dark,
            reported_height_px: None,
            scroll_offset: (0.0, 0.0),
            awaiting_revision_url: None,
            placeholder_thumb,
            placeholder_owned: false,
            captured_theme_dark: None,
            _placeholder_task: placeholder_task,
            _browser_sub: browser_sub,
        })
    }

    pub fn update_content(
        &mut self,
        update: HtmlRevisionUpdate<'_>,
        cx: &mut App,
    ) -> Result<bool, String> {
        let source_changed = self.thumb_key.content_hash != update.thumb_key.content_hash;
        let theme_changed = self.theme_dark != update.dark;
        if source_changed {
            validate_html_artifact(update.source)?;
            let (_, next_url) = self.server.publish_revision(update.source, update.dark);
            self.thumb_key = update.thumb_key;
            self.theme_dark = update.dark;
            self.captured_theme_dark = None;
            self.reported_height_px = None;
            self.scroll_offset = (0.0, 0.0);
            self.awaiting_revision_url = Some(next_url.clone());
            self.marks_key = update.marks_key;
            self.browser.update(cx, |b, cx| {
                b.load_sandbox_revision(next_url, cx);
                b.push_sandbox_bridge_payload(update_bridge_payload(update.version, update.title));
                if update.marks_key != 0 {
                    b.sync_sandbox_marks(update.marks);
                }
            });
            return Ok(true);
        }
        if theme_changed {
            self.theme_dark = update.dark;
            self.thumb_key.is_dark = update.dark;
            self.captured_theme_dark = None;
            self.browser
                .read(cx)
                .push_sandbox_bridge_payload(theme_bridge_payload(update.dark));
        }
        self.sync_marks(update.marks, update.marks_key, cx);
        Ok(false)
    }

    pub fn handle_bridge_event(&mut self, event: &SandboxBridgeEvent) {
        match event {
            SandboxBridgeEvent::Resize { height_px }
            | SandboxBridgeEvent::McpSizeChanged { height_px } => {
                self.reported_height_px = Some(*height_px);
            }
            SandboxBridgeEvent::Scroll { x, y } => {
                self.scroll_offset = (*x, *y);
            }
            _ => {}
        }
    }

    pub fn is_awaiting_revision_frame(&mut self, cx: &App) -> bool {
        let Some(expected) = self.awaiting_revision_url.as_deref() else {
            return false;
        };
        if self.browser.read(cx).latest_frame_url() == Some(expected) {
            self.awaiting_revision_url = None;
            false
        } else {
            true
        }
    }

    pub const fn scroll_offset(&self) -> (f32, f32) {
        self.scroll_offset
    }

    pub const fn reported_height_px(&self) -> Option<f32> {
        self.reported_height_px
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

    pub fn shows_page(&self, cx: &App) -> bool {
        self.placeholder_thumb.is_some() || !self.is_surface_booting(cx)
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

    pub fn accept_decoded_placeholder(&mut self, img: Arc<RenderImage>, cx: &mut App) -> bool {
        self._placeholder_task = None;
        if !self.is_surface_booting(cx) {
            drop_render_image(img, cx);
            return false;
        }
        self.clear_placeholder_thumb(cx);
        self.placeholder_thumb = Some(img);
        self.placeholder_owned = true;
        true
    }

    pub fn clear_placeholder_thumb(&mut self, cx: &mut App) -> bool {
        self._placeholder_task = None;
        let Some(img) = self.placeholder_thumb.take() else {
            return false;
        };
        if std::mem::take(&mut self.placeholder_owned) {
            drop_render_image(img, cx);
        }
        true
    }

    pub fn sync_marks(&mut self, marks: Vec<SandboxAnnotationMark>, marks_key: u64, cx: &mut App) {
        if self.marks_key != marks_key {
            self.marks_key = marks_key;
            self.browser.update(cx, |b, _| b.sync_sandbox_marks(marks));
        }
    }
}

pub fn render_html_preview(
    id: &str,
    live: Result<&HtmlLivePreview, &str>,
    p: &SagePalette,
    cx: &App,
) -> AnyElement {
    let preview = match live {
        Ok(preview) => preview,
        Err(reason) => {
            let title = div()
                .text_size(ui_px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.danger)
                .child("Sandboxed HTML Preview Blocked");
            let reason = reason.to_owned();
            return v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(6.0))
                .child(title)
                .child(
                    div()
                        .text_size(ui_px(12.0))
                        .text_color(p.text_muted)
                        .child(reason),
                )
                .into_any_element();
        }
    };
    let placeholder = preview.placeholder_thumb.clone();
    let placeholder = placeholder.filter(|_| preview.is_surface_booting(cx));
    let placeholder = placeholder.map(|thumb| {
        let top_line = div().absolute().top_0().left_0().right_0();
        div()
            .debug_selector(|| format!("{id}-html-live-thumb-placeholder"))
            .absolute()
            .inset_0()
            .bg(p.window)
            .occlude()
            .child(
                img(ImageSource::Render(thumb))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .child(top_line.h(px(2.0)).bg(p.accent))
    });
    let min_h = preview.reported_height_px().map(|h| h.min(2000.0));
    div()
        .debug_selector(|| format!("{id}-html-live"))
        .relative()
        .flex_1()
        .min_h(px(min_h.unwrap_or(0.0)))
        .size_full()
        .child(preview.browser.clone())
        .children(placeholder)
        .into_any_element()
}
