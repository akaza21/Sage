//! Cached snapshot backdrop surface (`T1.2`): paints a 1:1 left-anchored decoded JPEG frame
//! with a subtle `2px` accent loading hairline while Chromium wakes, never forwarding blind
//! pointer or keyboard input to CDP.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, ImageSource, Img,
    InteractiveElement, IntoElement, ParentElement, Pixels, RenderImage, Stateful, Styled, Window,
    canvas, div, img, px,
};
use gpui_component::v_flex;
use sage_core::sync::lock;
use sage_core::time::now_millis;

use crate::theme::SagePalette;

use super::omnibox_rules::origin_of_url;
use super::snapshot_cache::{
    CachedSnapshotFrame, SnapshotKey, SnapshotRecord, decode_snapshot_record,
    evict_tab_ram_snapshot, lookup_shared_snapshot, shared_snapshot_cache,
    snapshot_clear_generation, snapshots_dir,
};
use super::snapshot_disk::write_pinned_to_disk_checked;
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame, MeasuredLayoutCell};

pub(super) fn render_blank_page(id: &'static str, p: SagePalette) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_1()
        .size_full()
        .bg(p.window)
        .into_any_element()
}

pub(super) fn frame_picture(
    id: &'static str,
    image: &Arc<RenderImage>,
    size: (f32, f32),
) -> Stateful<Img> {
    img(ImageSource::Render(image.clone()))
        .id(id)
        .debug_selector(move || id.into())
        .w(px(size.0))
        .h(px(size.1))
        .flex_shrink_0()
}

pub(super) fn drop_replaced_surface(
    old: EngineSurface,
    last_live: Option<&LiveFrame>,
    cx: &mut gpui::App,
) {
    match old {
        EngineSurface::Live(f) if !last_live.is_some_and(|l| Arc::ptr_eq(&l.image, &f.image)) => {
            crate::editor::image_tab::drop_render_image(f.image, cx);
        }
        EngineSurface::Snapshot(f) => crate::editor::image_tab::drop_render_image(f.image, cx),
        _ => {}
    }
}

pub(super) fn render_snapshot_surface(
    pane: &BrowserPane,
    frame: &CachedSnapshotFrame,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let draw_w = frame.draw_width.max(1.0);
    let draw_h = frame.draw_height.max(1.0);
    let frame_bg = if pane.viewport == DeviceViewport::Desktop {
        frame.edge_bg.map(gpui::Hsla::from).unwrap_or(p.window)
    } else {
        p.window
    };

    v_flex()
        .flex_1()
        .min_h(px(280.0))
        .w_full()
        .child(
            div()
                .id("browser-snapshot-frame")
                .debug_selector(|| "browser-snapshot-frame".into())
                .relative()
                .flex_1()
                .min_h(px(260.0))
                .w_full()
                .bg(frame_bg)
                .overflow_hidden()
                .child(
                    canvas(
                        pane.measure_into(&pane.frame_bounds, true, cx),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(frame_picture(
                    "browser-snapshot-img",
                    &frame.image,
                    (draw_w, draw_h),
                ))
                .child(
                    div()
                        .id("browser-snapshot-loading")
                        .debug_selector(|| "browser-snapshot-loading".into())
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(p.accent),
                ),
        )
        .into_any_element()
}

impl BrowserPane {
    pub fn is_surface_snapshot(&self) -> bool {
        matches!(self.surface, EngineSurface::Snapshot(_))
    }
    pub fn has_last_live_frame(&self) -> bool {
        self.last_live_frame.is_some()
    }

    pub(crate) fn install_cached_snapshot(
        &mut self,
        frame: CachedSnapshotFrame,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.surface,
            EngineSurface::Live(_) | EngineSurface::Error(_)
        ) || frame.dark_mode != self.last_dark_mode
        {
            crate::editor::image_tab::drop_render_image(frame.image, cx);
            return;
        }
        self.replace_surface(EngineSurface::Snapshot(frame), cx);
        cx.notify();
    }

    pub(super) fn stash_snapshot_and_evict_bgra(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() || !self.surface.is_painted() {
            return;
        }
        let Some(frame) = self.latest_frame().filter(|f| !f.is_error_page) else {
            return;
        };
        let (Some(jpeg), Some(origin)) = (frame.jpeg_bytes.clone(), origin_of_url(&frame.url))
        else {
            // F1: never evict BGRA when no restorable snapshot exists (oversized/sensitive/error).
            return;
        };
        let (profile_dir, pinned_app_id) = {
            let s = self.state.read(cx);
            let meta = self.browser_tab_id.and_then(|tid| s.browser_tab_meta(tid));
            let same_origin_pin = meta.and_then(|m| m.pinned_app_id.clone()).filter(|aid| {
                self.pinned_apps
                    .iter()
                    .find(|a| a.id == *aid)
                    .is_none_or(|a| a.allowed_origin == origin)
            });
            (s.runtime.profile_dir().to_path_buf(), same_origin_pin)
        };
        let rec = SnapshotRecord {
            jpeg,
            url: frame.url.clone(),
            origin,
            dark_mode: self.last_dark_mode,
            viewport_width: frame.viewport_width,
            viewport_height: frame.viewport_height,
            draw_width: frame.draw_width,
            draw_height: frame.draw_height,
            edge_bg: frame.edge_bg,
            updated_at_ms: now_millis(),
        };
        let cache = shared_snapshot_cache(&profile_dir);
        let stashed = if let Some(app_id) = pinned_app_id {
            let write_gen = snapshot_clear_generation();
            let inserted =
                lock(&cache).put_for_freeze(SnapshotKey::PinnedApp(app_id.clone()), rec.clone());
            if inserted {
                let disk_dir = snapshots_dir(&profile_dir);
                cx.background_spawn(async move {
                    let _ = write_pinned_to_disk_checked(&disk_dir, &app_id, &rec, Some(write_gen));
                })
                .detach();
            }
            inserted
        } else if let Some(tid) = self.browser_tab_id {
            lock(&cache).put_for_freeze(SnapshotKey::Tab(tid), rec)
        } else {
            false
        };
        if stashed {
            self.frame_bounds.set(None);
            self.replace_surface(EngineSurface::FrozenEvicted, cx);
            self.set_last_live_frame(None, cx);
        }
    }

    pub(super) fn release_tab_ram_snapshot(&self, cx: &gpui::App) {
        if let Some(tid) = self.browser_tab_id {
            evict_tab_ram_snapshot(self.state.read(cx).runtime.profile_dir(), tid);
        }
    }

    #[doc(hidden)]
    pub fn test_install_live_frame(&mut self, url: &str, jpeg: &[u8], cx: &mut Context<Self>) {
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, jpeg.to_vec())
            .to_image_data(cx.svg_renderer())
            .expect("a readable test picture");
        let frame = LiveFrame {
            image,
            jpeg_bytes: super::snapshot_cache::retain_snapshot_jpeg(url, false, jpeg),
            title: "Test".into(),
            url: url.into(),
            can_go_back: false,
            can_go_forward: false,
            viewport_width: 800,
            viewport_height: 600,
            draw_width: 800.0,
            draw_height: 600.0,
            edge_bg: None,
            is_error_page: false,
            same_document: false,
            scroll_offset: None,
            nav_gen: 1,
            dark_mode: false,
            is_blank_frame: false,
        };
        self.current_url = Some(url.into());
        self.set_last_live_frame(Some(frame.clone()), cx);
        self.replace_surface(EngineSurface::Live(frame), cx);
    }

    pub fn restore_snapshot_for_wake(
        &mut self,
        pinned_hint: Option<(Option<String>, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.mode.is_artifact_sandbox()
            || matches!(
                self.surface,
                EngineSurface::Live(_) | EngineSurface::Error(_) | EngineSurface::Snapshot(_)
            )
        {
            return;
        }
        let (profile_dir, dark_mode, key, expected) = {
            let s = self.state.read(cx);
            let meta = self.browser_tab_id.and_then(|tid| s.browser_tab_meta(tid));
            let (app_id, url) = pinned_hint.unwrap_or_else(|| {
                (
                    meta.and_then(|m| m.pinned_app_id.clone()),
                    self.current_url
                        .clone()
                        .or_else(|| meta.and_then(|m| m.url.clone()))
                        .unwrap_or_default(),
                )
            });
            let key = app_id
                .map(SnapshotKey::PinnedApp)
                .or_else(|| self.browser_tab_id.map(SnapshotKey::Tab));
            (
                s.runtime.profile_dir().to_path_buf(),
                s.palette().is_dark,
                key,
                url,
            )
        };
        let Some(key) = key else {
            return;
        };
        if expected.trim().is_empty() {
            return;
        }
        let svg = cx.svg_renderer();
        self.snapshot_decode_task = Some(cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_spawn(async move {
                    let rec = lookup_shared_snapshot(&profile_dir, &key, &expected, dark_mode)?;
                    decode_snapshot_record(&rec, &svg)
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.snapshot_decode_task = None;
                if let Some(frame) = decoded {
                    pane.install_cached_snapshot(frame, cx);
                }
            });
        }));
    }

    pub fn preview_thumbnail(&self) -> Option<Arc<gpui::RenderImage>> {
        self.latest_frame().map(|f| Arc::clone(&f.image))
    }

    fn latest_frame(&self) -> Option<&LiveFrame> {
        match &self.surface {
            EngineSurface::Live(f) => Some(f),
            _ => self.last_live_frame.as_ref(),
        }
    }

    fn sandbox_frame(&self) -> Option<&LiveFrame> {
        self.latest_frame()
            .filter(|_| self.mode.is_artifact_sandbox())
    }

    pub(super) fn measure_into(
        &self,
        measured: &Rc<Cell<Option<Bounds<Pixels>>>>,
        resizes_page: bool,
        cx: &Context<Self>,
    ) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        let (measured, layout) = (measured.clone(), self.measured_layout.clone());
        let (pending_wake, pane) = (self.pending_wake_capture, cx.entity());
        move |bounds, window, cx| {
            measured.set(Some(bounds));
            if resizes_page {
                notify_bounds_change(bounds, window, &layout, &pane, pending_wake, cx);
            }
        }
    }

    pub fn is_surface_live(&self) -> bool {
        matches!(self.surface, EngineSurface::Live(_))
    }

    pub fn is_surface_booting(&self) -> bool {
        matches!(self.surface, EngineSurface::BlankPage)
    }

    /// Cheap zero-clone `(dark_mode, is_blank_frame)` metadata for the active sandbox frame.
    pub fn latest_frame_meta(&self) -> Option<(bool, bool)> {
        let frame = self.sandbox_frame()?;
        frame.jpeg_bytes.as_ref()?;
        Some((frame.dark_mode, frame.is_blank_frame))
    }

    /// Returns the retained CDP JPEG bytes, CSS viewport dimensions, and rendered theme flag for
    /// sandboxed HTML artifact previews (`None` for regular browser tabs).
    pub fn latest_frame_jpeg(&self) -> Option<(Arc<[u8]>, u32, u32, bool)> {
        let frame = self.sandbox_frame()?;
        let bytes = frame.jpeg_bytes.as_ref()?;
        Some((
            Arc::clone(bytes),
            frame.viewport_width,
            frame.viewport_height,
            frame.dark_mode,
        ))
    }
}

fn notify_bounds_change(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    measured_layout: &MeasuredLayoutCell,
    entity: &Entity<BrowserPane>,
    pending_wake: bool,
    cx: &mut gpui::App,
) {
    let w = f32::from(bounds.size.width).round().max(0.0) as u32;
    let h = f32::from(bounds.size.height).round().max(0.0) as u32;
    let scale_x100 = (window.scale_factor() * 100.0).round().max(100.0) as u32;
    let ent = entity.clone();
    let key = (w, h, scale_x100);
    if w < 160 || h < 160 {
        if pending_wake {
            window.defer(cx, move |_, cx| {
                ent.update(cx, |p, _| p.pending_wake_capture = false)
            });
        }
        return;
    }
    if measured_layout.get() != Some(key) {
        measured_layout.set(Some(key));
        let scale = f64::from(scale_x100) / 100.0;
        window.defer(cx, move |_, cx| {
            ent.update(cx, |p, cx| p.on_measured_bounds_changed(scale, cx))
        });
    } else if pending_wake {
        window.defer(cx, move |_, cx| {
            ent.update(cx, |p, cx| p.flush_pending_wake_capture(cx))
        });
    }
}
