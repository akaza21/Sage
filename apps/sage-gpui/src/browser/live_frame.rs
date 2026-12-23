use std::sync::Arc;

use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};

use super::chromium::FrameSnapshot;

#[derive(Clone)]
pub(super) struct LiveFrame {
    pub image: Arc<RenderImage>,
    pub jpeg_bytes: Option<Arc<[u8]>>,
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub draw_width: f32,
    pub draw_height: f32,
    pub edge_bg: Option<gpui::Rgba>,
    pub is_error_page: bool,
    pub same_document: bool,
    pub scroll_offset: Option<(f64, f64)>,
    pub nav_gen: u64,
    pub dark_mode: bool,
    pub is_blank_frame: bool,
}

impl LiveFrame {
    pub(super) fn decode(
        s: FrameSnapshot,
        retain_sandbox_jpeg: bool,
        svg: &SvgRenderer,
    ) -> Result<Self, String> {
        let (mut jpeg_bytes, raw_oversized) = if retain_sandbox_jpeg {
            (
                super::viewport_hygiene::retain_sandbox_frame_jpeg(
                    true,
                    s.is_error_page,
                    &s.image_bytes,
                ),
                false,
            )
        } else {
            let jb = super::snapshot_cache::retain_snapshot_jpeg(
                &s.url,
                s.is_error_page,
                &s.image_bytes,
            );
            let over = !s.is_error_page
                && jb.is_none()
                && !s.image_bytes.is_empty()
                && super::snapshot_cache::is_cacheable_snapshot_url(&s.url);
            (jb, over)
        };
        let image = Image::from_bytes(ImageFormat::Jpeg, s.image_bytes)
            .to_image_data(svg.clone())
            .map_err(|e| format!("Screenshot decode failed: {e}"))?;
        if raw_oversized && let Some(bgra) = image.as_bytes(0) {
            let sz = image.size(0);
            jpeg_bytes = sage_workbench_store::encode_bgra_snapshot_jpeg(
                bgra,
                u32::from(sz.width),
                u32::from(sz.height),
                s.viewport_width.max(s.viewport_height),
                super::snapshot_cache::MAX_SNAPSHOT_JPEG_BYTES,
            )
            .map(Arc::from);
        }
        let is_blank_frame = retain_sandbox_jpeg
            && jpeg_bytes.is_some()
            && super::viewport_hygiene::is_uniform_bgra_frame(&image);
        let draw_w = s.draw_width.max(1.0);
        let draw_h = s.draw_height.max(1.0);
        let edge_bg = super::viewport_hygiene::sample_right_edge_bg(&image, s.viewport_width);
        Ok(Self {
            image,
            jpeg_bytes,
            title: s.title,
            url: s.url,
            can_go_back: s.can_go_back,
            can_go_forward: s.can_go_forward,
            viewport_width: s.viewport_width,
            viewport_height: s.viewport_height,
            draw_width: draw_w,
            draw_height: draw_h,
            edge_bg,
            is_error_page: s.is_error_page,
            same_document: s.same_document,
            scroll_offset: s.scroll_offset,
            nav_gen: s.nav_gen,
            dark_mode: s.dark_mode,
            is_blank_frame,
        })
    }
}
