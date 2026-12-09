use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, State, Webview};

const COVER_CAPTURE_MIN_INTERVAL: Duration = Duration::from_millis(1_500);
const COVER_CAPTURE_SETTLE_DELAY: Duration = Duration::from_millis(250);

fn plan_cover_capture_delay(last_capture: Option<Instant>, now: Instant) -> Duration {
    match last_capture {
        Some(prev) => {
            let elapsed = now.saturating_duration_since(prev);
            COVER_CAPTURE_MIN_INTERVAL
                .saturating_sub(elapsed)
                .max(COVER_CAPTURE_SETTLE_DELAY)
        }
        None => COVER_CAPTURE_SETTLE_DELAY,
    }
}

/// Pre-captures a cover snapshot at idle after navigation, route change, zoom,
/// or visible transition so drag/cover hiding is instant (0 ms) and never
/// blocks on CDP `Page.captureScreenshot`.
pub(crate) fn schedule_idle_cover_capture(app: AppHandle, tab_id: String, webview: Webview) {
    let now = Instant::now();
    let delay = app.try_state::<BrowserState>().and_then(|state| {
        state.tabs.lock().ok().and_then(|mut tabs| {
            let tab = tabs.entries.get_mut(&tab_id)?;
            if tab.covered || tab.cover_capture_pending {
                return None;
            }
            tab.cover_capture_pending = true;
            Some(plan_cover_capture_delay(tab.last_cover_capture_at, now))
        })
    });
    let Some(delay) = delay else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let expected = app.try_state::<BrowserState>().and_then(|state| {
            state.tabs.lock().ok().and_then(|mut tabs| {
                let tab = tabs.entries.get_mut(&tab_id)?;
                tab.cover_capture_pending = false;
                if tab.covered || tab.nav.loading {
                    return None;
                }
                tab.last_cover_capture_at = Some(Instant::now());
                Some((tab.nav.document_revision, tab.zoom_percent))
            })
        });
        let Some((expected_doc_rev, expected_zoom)) = expected else {
            return;
        };
        let captured = tauri::async_runtime::spawn_blocking(move || {
            platform::bridge().capture_cover_snapshot(&webview)
        })
        .await
        .ok()
        .flatten();
        if let Some(data_url) = captured
            && let Some(state) = app.try_state::<BrowserState>()
            && let Ok(mut tabs) = state.tabs.lock()
        {
            tabs.store_cover_snapshot_for_revision(
                &tab_id,
                expected_doc_rev,
                expected_zoom,
                data_url,
                Instant::now(),
            );
        }
    });
}

use super::{
    BrowserState, BrowserTabs, page_controls::browser_hide, platform,
    platform::BrowserPlatformBridge,
};
use sage_browser::PageVisibility;

#[derive(Clone, Copy, Debug, PartialEq)]
enum PlacementGrid {
    /// One device pixel: WebView2 places in physical pixels, and AppKit
    /// frames take fractional points.
    DevicePixel,
    /// One logical pixel: GTK 3 allocations are whole logical pixels.
    #[cfg_attr(
        not(any(target_os = "linux", test)),
        expect(dead_code, reason = "only the Linux build uses it")
    )]
    LogicalPixel,
}

#[cfg(target_os = "linux")]
const PLATFORM_GRID: PlacementGrid = PlacementGrid::LogicalPixel;
#[cfg(not(target_os = "linux"))]
const PLATFORM_GRID: PlacementGrid = PlacementGrid::DevicePixel;

/// Absorbs float error in CSS rectangles that already sit on the grid.
const GRID_TOLERANCE: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Rounds inward so the page never covers the chrome around it. `None` when
/// nothing of the frame is left to show.
fn snap_inward(frame: Frame, scale: f64, grid: PlacementGrid) -> Option<Frame> {
    let units_per_logical = match grid {
        PlacementGrid::DevicePixel => scale,
        PlacementGrid::LogicalPixel => 1.0,
    };
    let up = |value: f64| (value * units_per_logical - GRID_TOLERANCE).ceil();
    let down = |value: f64| (value * units_per_logical + GRID_TOLERANCE).floor();
    let (left, top) = (up(frame.x), up(frame.y));
    let (right, bottom) = (down(frame.x + frame.width), down(frame.y + frame.height));
    (right > left && bottom > top).then(|| Frame {
        x: left / units_per_logical,
        y: top / units_per_logical,
        width: (right - left) / units_per_logical,
        height: (bottom - top) / units_per_logical,
    })
}

#[tauri::command]
pub(crate) async fn browser_set_bounds(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if ![x, y, width, height].iter().all(|value| value.is_finite())
        || x < 0.0
        || y < 0.0
        || width < 1.0
        || height < 1.0
        || width > 10000.0
        || height > 10000.0
    {
        return Err("invalid browser bounds".into());
    }
    let _ = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    let (webview, visibility) = unlocked_tab(&state.tabs, &tab_id)?;
    let target = NativeTarget {
        state,
        tab_id,
        webview,
        visibility,
    };
    place_or_hide(
        &target,
        Frame {
            x,
            y,
            width,
            height,
        },
        PLATFORM_GRID,
    )
    .await
}

trait BoundsTarget {
    fn scale(&self) -> Result<f64, String>;
    fn place(&self, frame: Frame) -> Result<(), String>;
    async fn hide(&self) -> Result<(), String>;
}

/// Hides the page when nothing of the frame is left to show, so it never
/// stays visible at its previous bounds.
async fn place_or_hide(
    target: &impl BoundsTarget,
    css: Frame,
    grid: PlacementGrid,
) -> Result<(), String> {
    match snap_inward(css, target.scale()?, grid) {
        Some(frame) => target.place(frame),
        None => target.hide().await,
    }
}

struct NativeTarget<'a> {
    state: State<'a, BrowserState>,
    tab_id: String,
    webview: Webview,
    visibility: Arc<PageVisibility>,
}

impl BoundsTarget for NativeTarget<'_> {
    // Native getters wait on the main thread, whose WebView2 callbacks take
    // `tabs`, so the caller holds no lock here.
    fn scale(&self) -> Result<f64, String> {
        self.state.scale_factor(&self.webview)
    }

    fn place(&self, frame: Frame) -> Result<(), String> {
        let webview = &self.webview;
        webview
            .set_bounds(Rect {
                position: LogicalPosition::new(frame.x, frame.y).into(),
                size: LogicalSize::new(frame.width, frame.height).into(),
            })
            .map_err(|error| error.to_string())?;
        // A page frozen for an Annotate comment stays hidden until the comment
        // is done. The check runs on the main thread, where Annotate's hide runs
        // too and only after it marks the page frozen, so a show checked before
        // the mark is always followed by that hide.
        let app = webview.app_handle().clone();
        let shown = webview.clone();
        let visibility = self.visibility.clone();
        let tab_id = self.tab_id.clone();
        app.clone()
            .run_on_main_thread(move || {
                let state = app.state::<BrowserState>();
                let was_covered = if let Ok(mut tabs) = state.tabs.lock() {
                    let covered = tabs.entries.get(&tab_id).is_some_and(|tab| tab.covered);
                    tabs.mark_active(&tab_id);
                    covered
                } else {
                    false
                };
                let became_visible = visibility.place();
                if became_visible {
                    platform::bridge().set_memory_target(&shown, false);
                }
                if state.annotate.placed(&tab_id) {
                    if let Err(error) = shown.show() {
                        tracing::warn!("browser show failed for {tab_id}: {error}");
                    } else if was_covered || became_visible {
                        schedule_idle_cover_capture(app.clone(), tab_id, shown);
                    }
                }
            })
            .map_err(|error| error.to_string())
    }

    async fn hide(&self) -> Result<(), String> {
        let app = self.webview.app_handle().clone();
        browser_hide(app, self.state.clone(), self.tab_id.clone(), None)
            .await
            .map(|_| ())
    }
}

/// Copies out `label`'s handle and placement flag, releasing `tabs` before
/// the caller touches the native webview.
fn unlocked_tab<T: Clone>(
    tabs: &Mutex<BrowserTabs<T>>,
    label: &str,
) -> Result<(T, Arc<PageVisibility>), String> {
    let tabs = tabs.lock().map_err(|error| error.to_string())?;
    let tab = tabs.entries.get(label).ok_or("browser tab unavailable")?;
    Ok((tab.handle.clone(), tab.visibility.clone()))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use std::cell::RefCell;

    use super::{
        BoundsTarget, COVER_CAPTURE_MIN_INTERVAL, COVER_CAPTURE_SETTLE_DELAY, Frame, PlacementGrid,
        place_or_hide, plan_cover_capture_delay, snap_inward, unlocked_tab,
    };
    use crate::browser::BrowserTabs;

    struct FakePage {
        scale: f64,
        shown: RefCell<Option<Frame>>,
    }

    impl BoundsTarget for FakePage {
        fn scale(&self) -> Result<f64, String> {
            Ok(self.scale)
        }

        fn place(&self, frame: Frame) -> Result<(), String> {
            *self.shown.borrow_mut() = Some(frame);
            Ok(())
        }

        async fn hide(&self) -> Result<(), String> {
            *self.shown.borrow_mut() = None;
            Ok(())
        }
    }

    #[test]
    fn a_frame_that_snaps_to_nothing_hides_the_page_until_it_is_drawable_again() {
        let page = FakePage {
            scale: 1.25,
            shown: RefCell::new(None),
        };
        let place = |css| {
            tauri::async_runtime::block_on(place_or_hide(&page, css, PlacementGrid::DevicePixel))
                .unwrap();
        };
        place(frame(8.0, 40.0, 320.0, 200.0));
        assert_eq!(*page.shown.borrow(), Some(frame(8.0, 40.0, 320.0, 200.0)));
        // At 125% a 1 px frame from x = 10.1 holds no whole device pixel.
        place(frame(10.1, 40.0, 1.0, 200.0));
        assert_eq!(*page.shown.borrow(), None);
        place(frame(8.0, 40.0, 320.0, 200.0));
        assert_eq!(*page.shown.borrow(), Some(frame(8.0, 40.0, 320.0, 200.0)));
    }

    #[test]
    fn the_tab_lock_is_free_before_any_native_call() {
        let tabs = Mutex::new(BrowserTabs::<usize>::new());
        tabs.lock().unwrap().insert("browser-1".into(), 7, false);
        let (handle, _visibility) = unlocked_tab(&tabs, "browser-1").unwrap();
        assert_eq!(handle, 7);
        assert!(tabs.try_lock().is_ok());
        assert!(unlocked_tab(&tabs, "browser-2").is_err());
    }

    #[test]
    fn cover_snapshot_cache_evicts_oldest_entry_above_lru_cap() {
        let mut tabs = BrowserTabs::<usize>::new();
        let base = std::time::Instant::now();
        for index in 1..=5 {
            let label = format!("browser-{index}");
            tabs.insert(label.clone(), index, false);
            tabs.store_cover_snapshot(
                &label,
                format!("data:image/jpeg;base64,tab{index}"),
                base + std::time::Duration::from_secs(index as u64),
            );
        }
        assert!(
            tabs.entries
                .get("browser-1")
                .unwrap()
                .cover_snapshot
                .is_none()
        );
        for index in 2..=5 {
            let label = format!("browser-{index}");
            assert_eq!(
                tabs.entries.get(&label).unwrap().cover_snapshot.as_deref(),
                Some(format!("data:image/jpeg;base64,tab{index}").as_str())
            );
        }
    }

    #[test]
    fn cover_snapshot_capture_is_rejected_after_document_revision_or_zoom_changes() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 1, false);
        assert!(tabs.start_navigation("browser-1", 1, "https://example.com/a"));
        assert!(tabs.finish_navigation("browser-1", 1, Some("https://example.com/a")));
        let rev_a = tabs.entries["browser-1"].nav.document_revision;
        let zoom_a = tabs.entries["browser-1"].zoom_percent;

        // Navigation N+1 commits before N's async CDP capture returns.
        assert!(tabs.start_navigation("browser-1", 2, "https://example.com/b"));
        assert!(tabs.finish_navigation("browser-1", 2, Some("https://example.com/b")));
        assert!(
            !tabs.store_cover_snapshot_for_revision(
                "browser-1",
                rev_a,
                zoom_a,
                "data:image/jpeg;base64,stale-a".into(),
                std::time::Instant::now(),
            ),
            "stale capture from previous document must be rejected"
        );
        assert!(tabs.entries["browser-1"].cover_snapshot.is_none());

        // Current revision capture succeeds.
        let rev_b = tabs.entries["browser-1"].nav.document_revision;
        assert!(tabs.store_cover_snapshot_for_revision(
            "browser-1",
            rev_b,
            zoom_a,
            "data:image/jpeg;base64,fresh-b".into(),
            std::time::Instant::now(),
        ));
        assert_eq!(
            tabs.entries["browser-1"].cover_snapshot.as_deref(),
            Some("data:image/jpeg;base64,fresh-b")
        );

        // In-page route change clears the old snapshot and bumps document_revision.
        assert!(tabs.source_changed("browser-1", "https://example.com/b#section"));
        assert!(tabs.entries["browser-1"].cover_snapshot.is_none());
        assert!(!tabs.store_cover_snapshot_for_revision(
            "browser-1",
            rev_b,
            zoom_a,
            "data:image/jpeg;base64,stale-b".into(),
            std::time::Instant::now(),
        ));

        // Zoom change rejects captures taken at the previous zoom level.
        let rev_c = tabs.entries["browser-1"].nav.document_revision;
        assert!(tabs.set_zoom_percent("browser-1", 125));
        assert!(!tabs.store_cover_snapshot_for_revision(
            "browser-1",
            rev_c,
            zoom_a,
            "data:image/jpeg;base64,wrong-zoom".into(),
            std::time::Instant::now(),
        ));
    }

    #[test]
    fn cover_capture_delay_schedules_trailing_capture_within_rate_limit() {
        let base = std::time::Instant::now();
        assert_eq!(
            plan_cover_capture_delay(None, base),
            COVER_CAPTURE_SETTLE_DELAY
        );
        assert_eq!(
            plan_cover_capture_delay(Some(base), base + std::time::Duration::from_millis(300)),
            COVER_CAPTURE_MIN_INTERVAL - std::time::Duration::from_millis(300)
        );
        assert_eq!(
            plan_cover_capture_delay(Some(base), base + COVER_CAPTURE_MIN_INTERVAL),
            COVER_CAPTURE_SETTLE_DELAY
        );
    }

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_frame_on_the_grid_is_unchanged_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let on_grid = frame(8.0, 40.0, 320.0, 200.0);
            assert_eq!(
                snap_inward(on_grid, scale, PlacementGrid::DevicePixel),
                Some(on_grid),
                "scale {scale}"
            );
            assert_eq!(
                snap_inward(on_grid, scale, PlacementGrid::LogicalPixel),
                Some(on_grid),
                "scale {scale}"
            );
        }
    }

    #[test]
    fn fractional_edges_snap_inward_to_device_pixels() {
        let snapped = snap_inward(
            frame(10.1, 20.3, 100.0, 50.0),
            1.25,
            PlacementGrid::DevicePixel,
        )
        .unwrap();
        let device_edges = [
            snapped.x,
            snapped.y,
            snapped.x + snapped.width,
            snapped.y + snapped.height,
        ]
        .map(|edge| edge * 1.25);
        for (edge, expected) in device_edges.into_iter().zip([13.0, 26.0, 137.0, 87.0]) {
            assert!((edge - expected).abs() < 1e-9, "{edge} != {expected}");
        }
    }

    #[test]
    fn the_odd_device_pixel_at_scale_two_is_left_uncovered_on_the_logical_grid() {
        // 201 device pixels at scale 2 is 100.5 logical pixels, which GTK
        // cannot place: the page takes 100 and leaves half a pixel uncovered.
        let snapped = snap_inward(
            frame(0.0, 0.0, 100.5, 80.0),
            2.0,
            PlacementGrid::LogicalPixel,
        )
        .unwrap();
        assert_eq!(snapped, frame(0.0, 0.0, 100.0, 80.0));
        let snapped = snap_inward(
            frame(0.0, 0.0, 100.5, 80.0),
            2.0,
            PlacementGrid::DevicePixel,
        )
        .unwrap();
        assert_eq!(snapped, frame(0.0, 0.0, 100.5, 80.0));
    }

    #[test]
    fn the_page_never_crosses_the_frame_and_leaves_less_than_one_unit_per_edge() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for grid in [PlacementGrid::DevicePixel, PlacementGrid::LogicalPixel] {
                let unit = match grid {
                    PlacementGrid::DevicePixel => 1.0 / scale,
                    PlacementGrid::LogicalPixel => 1.0,
                };
                for step in 0..40 {
                    let offset = f64::from(step) * 0.137;
                    let css = frame(30.0 + offset, 48.0 + offset, 400.3 - offset, 260.7);
                    let snapped = snap_inward(css, scale, grid).unwrap();
                    let gaps = [
                        snapped.x - css.x,
                        snapped.y - css.y,
                        (css.x + css.width) - (snapped.x + snapped.width),
                        (css.y + css.height) - (snapped.y + snapped.height),
                    ];
                    for gap in gaps {
                        assert!(
                            (-1e-9..unit).contains(&gap),
                            "{grid:?} scale {scale} css {css:?} gap {gap}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn neighbouring_frames_never_overlap() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for grid in [PlacementGrid::DevicePixel, PlacementGrid::LogicalPixel] {
                let page = snap_inward(frame(0.0, 41.3, 500.0, 300.0), scale, grid).unwrap();
                assert!(page.y >= 41.3, "{grid:?} scale {scale}");
            }
        }
    }

    #[test]
    fn a_frame_thinner_than_one_unit_snaps_to_nothing() {
        assert_eq!(
            snap_inward(
                frame(10.2, 10.0, 1.0, 50.0),
                1.0,
                PlacementGrid::LogicalPixel
            ),
            None
        );
    }
}
