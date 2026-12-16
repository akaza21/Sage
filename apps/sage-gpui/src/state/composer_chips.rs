//! Composer context-chip lifecycle and prebuilt GPU thumbnail eviction (`P2-8`, `P3-9`).

use std::sync::Arc;

use gpui::{App, Context, Image, ImageFormat, RenderImage, SvgRenderer};
use sage_acp_protocol::intent::ImageMediaType;

use super::composer::{MAX_ATTACHMENTS, MAX_DRAFT_CHATS, retain_nonempty};
use super::{ComposerContextChip, MAX_CONTEXT_CHIPS, WorkbenchState};

fn decode_chip_thumbnails(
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
            Image::from_bytes(fmt, bytes.clone())
                .to_image_data(svg.clone())
                .ok()
        })
        .collect()
}

fn drop_chip_thumbnails(chip: &mut ComposerContextChip, cx: &mut App) {
    for thumb in chip.thumbnails.drain(..) {
        crate::editor::image_tab::drop_render_image(thumb, cx);
    }
}

impl WorkbenchState {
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
        let thumbnails = decode_chip_thumbnails(&images, &cx.svg_renderer());
        let id = format!("chip-{}", self.next_chip_id);
        self.next_chip_id += 1;
        self.composer_context_chips
            .entry(chat_key.to_owned())
            .or_default()
            .push(ComposerContextChip {
                id,
                label,
                payload,
                details,
                images,
                thumbnails,
                expanded: false,
            });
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
