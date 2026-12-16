//! Composer context-chip lifecycle and off-thread 48 px GPU thumbnail eviction (`W49-P2-7`, `P3-9`).

use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, Context, Image, ImageFormat, RenderImage, SvgRenderer};
use sage_acp_protocol::intent::ImageMediaType;

use super::composer::{MAX_ATTACHMENTS, MAX_DRAFT_CHATS, retain_nonempty};
use super::{ComposerContextChip, MAX_CONTEXT_CHIPS, WorkbenchState};

const CHIP_THUMB_EDGE: u32 = 48;

static DROPPED_CHIP_THUMBS: OnceLock<Mutex<Vec<Arc<RenderImage>>>> = OnceLock::new();

pub(super) fn queue_drop_chips(chips: Option<Vec<ComposerContextChip>>) {
    let mut thumbs = chips
        .into_iter()
        .flatten()
        .flat_map(|c| c.thumbnails)
        .peekable();
    if thumbs.peek().is_some() {
        DROPPED_CHIP_THUMBS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(thumbs);
    }
}

/// Packs raw top-down 32-bit BGRA pixels into a 54-byte uncompressed BMP (`apps/sage-gpui` keeps
/// `image`/`smallvec` out of direct deps under `--locked`) and builds a `RenderImage`.
fn bgra_to_render_image(
    width: u32,
    height: u32,
    bgra: &[u8],
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let file_size = 54u32.checked_add(pixel_bytes)?;
    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header[14..18].copy_from_slice(&40u32.to_le_bytes());
    header[18..22].copy_from_slice(&width.to_le_bytes());
    header[22..26].copy_from_slice(&(-(height as i32)).to_le_bytes());
    header[26..28].copy_from_slice(&1u16.to_le_bytes());
    header[28..30].copy_from_slice(&32u16.to_le_bytes());
    header[34..38].copy_from_slice(&pixel_bytes.to_le_bytes());
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(&header);
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(svg)
        .ok()
}

fn decode_chip_thumbs(
    images: &[(ImageMediaType, Vec<u8>)],
    svg: &SvgRenderer,
) -> Vec<Arc<RenderImage>> {
    images
        .iter()
        .filter_map(|(mt, bytes)| {
            let fmt = match mt {
                ImageMediaType::Png => ImageFormat::Png,
                ImageMediaType::Jpeg => ImageFormat::Jpeg,
                ImageMediaType::Webp => ImageFormat::Webp,
            };
            let decoded = Image::from_bytes(fmt, bytes.clone())
                .to_image_data(svg.clone())
                .ok()?;
            WorkbenchState::downscale_render_image(
                &decoded,
                CHIP_THUMB_EDGE,
                CHIP_THUMB_EDGE,
                svg.clone(),
            )
        })
        .collect()
}

pub(super) fn drop_chip_thumbnails(chip: &mut ComposerContextChip, cx: &mut App) {
    for thumb in chip.thumbnails.drain(..) {
        crate::editor::image_tab::drop_render_image(thumb, cx);
    }
}

impl WorkbenchState {
    pub(crate) fn drain_dropped_chip_thumbnails(cx: &mut App) {
        let Some(lock) = DROPPED_CHIP_THUMBS.get() else {
            return;
        };
        let queued = std::mem::take(
            &mut *lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for thumb in queued {
            crate::editor::image_tab::drop_render_image(thumb, cx);
        }
    }

    /// Downscales a decoded `RenderImage` into `(max_w, max_h)` using the shared BGRA box
    /// downsampler (`W49-P2-7`, `P2-1`).
    pub(crate) fn downscale_render_image(
        src: &RenderImage,
        max_w: u32,
        max_h: u32,
        svg: SvgRenderer,
    ) -> Option<Arc<RenderImage>> {
        let sz = src.size(0);
        let (sw, sh) = (u32::from(sz.width), u32::from(sz.height));
        let bytes = src.as_bytes(0)?;
        if sw == 0
            || sh == 0
            || bytes.len() != (sw as usize).checked_mul(sh as usize)?.checked_mul(4)?
        {
            return None;
        }
        let scale = (max_w as f64 / sw as f64)
            .min(max_h as f64 / sh as f64)
            .min(1.0);
        let tw = ((sw as f64 * scale).round() as u32).clamp(1, max_w);
        let th = ((sh as f64 * scale).round() as u32).clamp(1, max_h);
        let scaled = crate::browser::downsample_bgra(bytes, sw, sh, tw, th);
        bgra_to_render_image(tw, th, &scaled, svg)
    }

    pub fn push_context_chip(
        &mut self,
        chat_key: &str,
        label: String,
        payload: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.push_rich_context_chip(chat_key, label, payload, Vec::new(), Vec::new(), cx)
    }

    pub fn push_rich_context_chip(
        &mut self,
        chat_key: &str,
        label: String,
        payload: String,
        details: Vec<String>,
        mut images: Vec<(ImageMediaType, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        Self::drain_dropped_chip_thumbnails(cx);
        if !self.composer_context_chips.contains_key(chat_key)
            && self.composer_context_chips.len() >= MAX_DRAFT_CHATS
        {
            return self.reject_draft_toast("Too many chats have pending context chips.", cx);
        }
        let remaining = MAX_ATTACHMENTS.saturating_sub(self.pending_image_count(chat_key));
        if images.len() > remaining {
            images.truncate(remaining);
            self.push_toast(
                "Some screenshots were omitted (max 8 images per message).",
                false,
            );
        }
        if self
            .composer_context_chips
            .get(chat_key)
            .is_some_and(|l| l.len() >= MAX_CONTEXT_CHIPS)
        {
            return self.reject_draft_toast("Context chip limit reached (max 8 per message).", cx);
        }
        let id = format!("chip-{}", self.next_chip_id);
        self.next_chip_id += 1;
        let decode_inputs = images.clone();
        let chip_chat = chat_key.to_owned();
        let chip_id = id.clone();
        self.composer_context_chips
            .entry(chat_key.to_owned())
            .or_default()
            .push(ComposerContextChip {
                id,
                label,
                payload,
                details,
                images,
                thumbnails: Vec::new(),
                expanded: false,
            });
        if !decode_inputs.is_empty() {
            let svg = cx.svg_renderer();
            cx.spawn(async move |this, cx| {
                let thumbs = cx
                    .background_executor()
                    .spawn(async move { decode_chip_thumbs(&decode_inputs, &svg) })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if let Some(chip) = s
                        .composer_context_chips
                        .get_mut(&chip_chat)
                        .and_then(|list| list.iter_mut().find(|c| c.id == chip_id))
                    {
                        chip.thumbnails = thumbs;
                        cx.notify();
                    } else {
                        for t in thumbs {
                            crate::editor::image_tab::drop_render_image(t, cx);
                        }
                    }
                });
            })
            .detach();
        }
        cx.notify();
        true
    }

    pub fn toggle_context_chip_expanded(
        &mut self,
        chat_key: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(chip) = self
            .composer_context_chips
            .get_mut(chat_key)
            .and_then(|list| list.iter_mut().find(|c| c.id == id))
        {
            chip.expanded = !chip.expanded;
            cx.notify();
        }
    }

    pub fn remove_context_chip(&mut self, chat_key: &str, id: &str, cx: &mut Context<Self>) {
        Self::drain_dropped_chip_thumbnails(cx);
        if retain_nonempty(&mut self.composer_context_chips, chat_key, |c| {
            if c.id == id {
                drop_chip_thumbnails(c, cx);
                false
            } else {
                true
            }
        }) {
            cx.notify();
        }
    }

    pub fn clear_composer_extras(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        Self::drain_dropped_chip_thumbnails(cx);
        let a = self.composer_attachments.remove(chat_key).is_some();
        let chips = self.composer_context_chips.remove(chat_key);
        let c = chips.is_some();
        for mut chip in chips.into_iter().flatten() {
            drop_chip_thumbnails(&mut chip, cx);
        }
        if a || c {
            cx.notify();
        }
    }
}
