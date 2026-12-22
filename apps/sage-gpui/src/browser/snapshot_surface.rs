//! Cached snapshot backdrop surface (`T1.2`): paints a 1:1 left-anchored decoded JPEG frame
//! with a subtle `2px` accent loading hairline while Chromium wakes, never forwarding blind
//! pointer or keyboard input to CDP.

use gpui::{
    AnyElement, Context, ImageSource, InteractiveElement, IntoElement, ParentElement, Styled,
    canvas, div, img, px,
};
use gpui_component::v_flex;
use sage_core::time::now_millis;

use crate::theme::SagePalette;

use super::omnibox_rules::origin_of_url;
use super::snapshot_cache::{
    CachedSnapshotFrame, SnapshotKey, SnapshotRecord, decode_snapshot_record, shared_snapshot_cache,
};
use super::snapshot_disk::write_pinned_to_disk_in;
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame, notify_bounds_change};

pub(super) fn render_frozen_evicted(p: SagePalette) -> AnyElement {
    div()
        .id("browser-frozen-evicted")
        .debug_selector(|| "browser-frozen-evicted".into())
        .flex_1()
        .size_full()
        .bg(p.window)
        .into_any_element()
}

pub(super) fn drop_replaced_surface(
    old: EngineSurface,
    last_live: Option<&LiveFrame>,
    cx: &mut gpui::App,
) {
    match old {
        EngineSurface::Live(f)
            if !last_live.is_some_and(|l| std::sync::Arc::ptr_eq(&l.image, &f.image)) =>
        {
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
    let bounds_cell = pane.frame_bounds.clone();
    let measured_layout = pane.measured_layout.clone();
    let pending_wake = pane.pending_wake_capture;
    let entity = cx.entity();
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
                        move |bounds, window, cx| {
                            bounds_cell.set(Some(bounds));
                            notify_bounds_change(
                                bounds,
                                window,
                                &measured_layout,
                                &entity,
                                pending_wake,
                                cx,
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    img(ImageSource::Render(frame.image.clone()))
                        .id("browser-snapshot-img")
                        .debug_selector(|| "browser-snapshot-img".into())
                        .w(px(draw_w))
                        .h(px(draw_h))
                        .flex_shrink_0(),
                )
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
    pub fn is_surface_frozen_evicted(&self) -> bool {
        matches!(self.surface, EngineSurface::FrozenEvicted)
    }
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
        if !self.mode.is_artifact_sandbox() {
            let live = match &self.surface {
                EngineSurface::Live(f) => Some(f),
                _ => self.last_live_frame.as_ref(),
            };
            if let Some(frame) = live
                && !frame.is_error_page
                && let Some(jpeg) = frame.jpeg_bytes.clone()
                && let Some(origin) = origin_of_url(&frame.url)
            {
                let (profile_dir, pinned_app_id) = {
                    let s = self.state.read(cx);
                    let pid = self
                        .browser_tab_id
                        .and_then(|tid| s.browser_tab_meta(tid))
                        .and_then(|m| m.pinned_app_id.clone());
                    (s.runtime.profile_dir().to_path_buf(), pid)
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
                if let Some(app_id) = pinned_app_id {
                    let inserted = cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .put(SnapshotKey::PinnedApp(app_id.clone()), rec.clone());
                    if inserted {
                        let disk_dir = profile_dir.join("browser-snapshots");
                        cx.background_executor()
                            .spawn(async move {
                                let _ = write_pinned_to_disk_in(&disk_dir, &app_id, &rec);
                            })
                            .detach();
                    }
                } else if let Some(tid) = self.browser_tab_id {
                    let _ = cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .put(SnapshotKey::Tab(tid), rec);
                }
            }
        }
        if self.surface.is_painted() {
            self.frame_bounds.set(None);
            self.replace_surface(EngineSurface::FrozenEvicted, cx);
        }
        self.set_last_live_frame(None, cx);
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
                .background_executor()
                .spawn(async move {
                    let cache = shared_snapshot_cache(&profile_dir);
                    let rec = cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .lookup(&key, &expected, dark_mode)?;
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
}
