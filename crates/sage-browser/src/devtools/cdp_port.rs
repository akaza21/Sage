use serde_json::{Value, json};
use std::time::{Duration, Instant};

use crate::{
    BrowserAction, BrowserFailure, BrowserResult, ViewportRegion, WaitCondition,
    error::PageCaptureError,
};
use sage_core::limits::BROWSER_LIMITS;

use super::{
    capability::{DevtoolsPort, PageSnapshot},
    screenshot::{admit_jpeg, admit_png, capture_png_with_fallback, fit_factor, png_size},
    snapshot::{DocumentStamp, NativeNode, parse_ax_tree},
    transport::{CdpTransport, parse},
};

pub(crate) mod act;
pub(crate) mod embedded_frames;
pub(crate) mod evaluate;
pub(crate) mod highlight;
pub(crate) mod outcome;
pub(crate) mod screenshot;
pub(crate) mod world;
use outcome::{navigation_failure, navigation_matches};

const PROBE_FLOOR: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct CdpPort<T> {
    pub transport: T,
    world: world::AgentWorld,
    pub serializer: evaluate::Serializer,
}

impl<T: CdpTransport> CdpPort<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            world: world::AgentWorld::default(),
            serializer: evaluate::Serializer::default(),
        }
    }

    pub fn call(
        &self,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        self.transport
            .call(method, params, max_result_bytes, timeout)
    }

    pub fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
        self.transport.stamp()
    }

    pub fn capture_user_png(
        &mut self,
        expected_revision: &str,
    ) -> Result<(u32, u32, String), PageCaptureError> {
        let before = self
            .stamp()
            .map_err(|_| PageCaptureError::Unavailable("browser page unavailable"))?;
        if before.generation.to_string() != expected_revision {
            return Err(PageCaptureError::ScreenshotPageChanged);
        }
        let captured = capture_png_with_fallback(|scale| self.capture_image(None, "png", scale))
            .map_err(|error| match error {
                BrowserFailure::Capacity => PageCaptureError::ExceedsSizeLimit,
                _ => PageCaptureError::Unavailable("browser screenshot unavailable"),
            })?;
        if self
            .stamp()
            .map_err(|_| PageCaptureError::ScreenshotPageChanged)?
            != before
        {
            return Err(PageCaptureError::ScreenshotPageChanged);
        }
        Ok(captured)
    }

    fn capture_image(
        &mut self,
        region: Option<ViewportRegion>,
        format: &'static str,
        scale: f64,
    ) -> Result<(u32, u32, String), BrowserFailure> {
        highlight::clear(&self.transport);
        let metrics = self.call(
            "Page.getLayoutMetrics",
            "{}",
            65_536,
            Duration::from_secs(5),
        )?;
        let metrics: Value = parse(&metrics)?;
        let viewport = &metrics["cssVisualViewport"];
        let viewport_width = dimension(&viewport["clientWidth"])?;
        let viewport_height = dimension(&viewport["clientHeight"])?;
        let region = region.unwrap_or(ViewportRegion {
            x: 0,
            y: 0,
            width: viewport_width,
            height: viewport_height,
        });
        let within =
            |start: u32, length, limit| start.checked_add(length).is_some_and(|end| end <= limit);
        if !within(region.x, region.width, viewport_width)
            || !within(region.y, region.height, viewport_height)
        {
            return Err(BrowserFailure::InvalidRequest);
        }
        let (width, height) = (region.width, region.height);
        let (scaled_width, scaled_height) =
            crate::admit_capture_pixels(f64::from(width), f64::from(height), scale)?;
        if scaled_width > f64::from(BROWSER_LIMITS.screenshot_width)
            || scaled_height > f64::from(BROWSER_LIMITS.screenshot_height)
        {
            return Err(BrowserFailure::Capacity);
        }
        let mut data = self.screenshot(format, region, scale)?;
        if format == "png"
            && let Some(fit) = png_size(&data).and_then(|(w, h)| fit_factor(w, h))
        {
            data = self.screenshot(format, region, scale * fit)?;
        }
        let (width, height) = if format == "png" {
            admit_png(&data)?
        } else {
            admit_jpeg(width, height, &data)?;
            (width, height)
        };
        Ok((width, height, data))
    }

    fn screenshot(
        &mut self,
        format: &'static str,
        region: ViewportRegion,
        scale: f64,
    ) -> Result<String, BrowserFailure> {
        let params = json!({
            "format": format,
            "quality": 70,
            "fromSurface": true,
            "captureBeyondViewport": false,
            "clip": {"x": region.x, "y": region.y, "width": region.width, "height": region.height, "scale": scale},
        });
        let response = self.call(
            "Page.captureScreenshot",
            &params.to_string(),
            BROWSER_LIMITS.screenshot_bytes + 4096,
            Duration::from_secs(5),
        )?;
        let mut response: Value = parse(&response)?;
        match response["data"].take() {
            Value::String(data) => Ok(data),
            _ => Err(BrowserFailure::Unavailable),
        }
    }

    fn snapshot_ax_nodes(&self) -> Result<Vec<NativeNode>, BrowserFailure> {
        for depth in [BROWSER_LIMITS.snapshot_depth, 8, 4] {
            let params = json!({"depth": depth}).to_string();
            match self
                .call(
                    "Accessibility.getFullAXTree",
                    &params,
                    1_048_576,
                    Duration::from_secs(5),
                )
                .and_then(|payload| parse_ax_tree(&payload))
            {
                Ok(parsed) => return Ok(parsed),
                Err(BrowserFailure::Capacity) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(BrowserFailure::Capacity)
    }
}

pub fn release_developer_objects<T: CdpTransport>(transport: &T) {
    let _ = transport.observe(
        "Runtime.releaseObjectGroup",
        &crate::developer::release_params(),
        4096,
        Duration::from_secs(2),
    );
}

impl<T: CdpTransport> DevtoolsPort for CdpPort<T> {
    fn raw(&mut self, method: &str, params: &str) -> Result<String, BrowserFailure> {
        let deadline = Instant::now() + Duration::from_secs(30);
        if method == "Runtime.evaluate" {
            return self.bounded_evaluate(params, deadline);
        }
        let bounded;
        let params = if method == "Page.captureScreenshot" {
            bounded = self.bounded_screenshot(params, deadline)?;
            bounded.as_str()
        } else {
            params
        };
        self.transport.raw(
            method,
            params,
            BROWSER_LIMITS.cdp_result_bytes,
            world::left(deadline)?,
        )
    }

    fn release_developer_objects(&mut self) {
        self.transport.release_raw_objects();
    }

    fn navigate(&mut self, url: &str) -> Result<(String, u64), BrowserFailure> {
        let before = self.stamp()?;
        let response = self
            .call(
                "Page.navigate",
                &json!({"url":url}).to_string(),
                4096,
                Duration::from_secs(5),
            )
            .map_err(|error| navigation_failure(self.transport.issued(), error))?;
        let response: Value =
            serde_json::from_str(&response).map_err(|_| BrowserFailure::OutcomeUnknown)?;
        if response.get("errorText").is_some() || !response["frameId"].is_string() {
            return Err(BrowserFailure::OutcomeUnknown);
        }
        let issued_loader_id = response["loaderId"].as_str().map(str::to_owned);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(settled) = self.transport.settled(before)? {
                let settled_loader_id = if issued_loader_id.is_some() {
                    let tree = self
                        .transport
                        .observe("Page.getFrameTree", "{}", 4096, Duration::from_secs(5))
                        .map_err(|_| BrowserFailure::OutcomeUnknown)?;
                    let tree: Value =
                        serde_json::from_str(&tree).map_err(|_| BrowserFailure::OutcomeUnknown)?;
                    tree["frameTree"]["frame"]["loaderId"]
                        .as_str()
                        .map(str::to_owned)
                } else {
                    None
                };
                if !navigation_matches(
                    url,
                    issued_loader_id.as_deref(),
                    &settled.url,
                    settled_loader_id.as_deref(),
                ) {
                    return Err(BrowserFailure::OutcomeUnknown);
                }
                return Ok((settled.url, settled.navigation_id));
            }
            if Instant::now() >= deadline {
                return Err(BrowserFailure::OutcomeUnknown);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn snapshot(&mut self) -> Result<(DocumentStamp, Vec<NativeNode>), BrowserFailure> {
        let before = self.stamp()?;
        let nodes = self.snapshot_ax_nodes()?;
        if self.stamp()? != before {
            return Err(BrowserFailure::StaleHandle);
        }
        Ok((before, nodes))
    }

    fn snapshot_page(&mut self) -> Result<PageSnapshot, BrowserFailure> {
        let before = self.stamp()?;
        let (nodes, fallback_text) = match self.snapshot_ax_nodes() {
            Ok(nodes) => (nodes, None),
            Err(BrowserFailure::Capacity) => {
                let text = self.capture_fallback_visible_text(before.navigation_id)?;
                (Vec::new(), Some(text))
            }
            Err(error) => return Err(error),
        };
        let embedded_text = self.capture_oopif_text(
            BROWSER_LIMITS.snapshot_text_bytes,
            Instant::now() + embedded_frames::OOPIF_CAPTURE_BUDGET,
        );
        if self.stamp()? != before {
            return Err(BrowserFailure::StaleHandle);
        }
        Ok(PageSnapshot {
            stamp: before,
            nodes,
            fallback_text,
            embedded_text,
        })
    }
    fn act(
        &mut self,
        stamp: DocumentStamp,
        backend_id: u64,
        action: &BrowserAction,
    ) -> Result<bool, BrowserFailure> {
        act::perform(self, stamp, backend_id, action)
    }
    fn capture(&mut self, region: Option<ViewportRegion>) -> Result<BrowserResult, BrowserFailure> {
        let (width, height, data) = self.capture_image(region, "jpeg", 1.0)?;
        Ok(BrowserResult::Screenshot {
            width,
            height,
            jpeg_base64: data,
        })
    }

    fn stopped(&self) -> bool {
        self.transport.stopped()
    }

    fn matches(
        &mut self,
        condition: &WaitCondition,
        remaining: Duration,
    ) -> Result<bool, BrowserFailure> {
        let WaitCondition::Text { text } = condition else {
            return Err(BrowserFailure::StaleHandle);
        };
        let needle = serde_json::to_string(text).map_err(|_| BrowserFailure::InvalidRequest)?;
        let navigation = match self.stamp() {
            Ok(stamp) => Some(stamp.navigation_id),
            Err(BrowserFailure::Unavailable) => None,
            Err(error) => return Err(error),
        };
        let found = format!("document.body?.innerText?.includes({needle}) === true");
        let expression = match navigation {
            Some(_) => found,
            None => format!("document.readyState !== 'complete' && {found}"),
        };
        let deadline = Instant::now() + remaining.max(PROBE_FLOOR);
        match self.evaluate_in_agent_world(navigation, &expression, 4096, deadline) {
            Ok(value) => Ok(value.as_bool().unwrap_or(false)),
            Err(BrowserFailure::StaleHandle | BrowserFailure::OutcomeUnknown) => Ok(false),
            Err(BrowserFailure::Unavailable) if navigation.is_none() => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn dimension(value: &Value) -> Result<u32, BrowserFailure> {
    let value = value.as_f64().ok_or(BrowserFailure::Unavailable)?;
    if !value.is_finite() || value <= 0.0 || value > f64::from(u32::MAX) {
        return Err(BrowserFailure::Capacity);
    }
    Ok(value.ceil() as u32)
}
