//! Composer context-chip lifecycle and off-thread 48 px GPU thumbnail eviction (`W49-P2-7`, `P3-5`).

use std::sync::Arc;

use gpui::{App, Context, Image, ImageFormat, RenderImage, SvgRenderer};
use sage_acp_core::AttachedFile;
use sage_acp_protocol::intent::ImageMediaType;

use super::citation_format::{
    CITATION_CHIP_PREVIEW_CHARS, MAX_CITATION_COMMENT_BYTES, MAX_CITATION_LABEL_BYTES,
    MAX_CITATION_QUOTE_BYTES, format_citation_payload, line_comment_text, quote_preview,
    sanitize_multiline_bounded, sanitize_single_line_bounded,
};
use super::composer::{MAX_ATTACHMENTS, MAX_DRAFT_CHATS, retain_nonempty};
use super::{
    ComposerAttachment, ComposerCitationMeta, ComposerContextChip, MAX_CONTEXT_CHIPS,
    WorkbenchState,
};

const CHIP_THUMB_EDGE: u32 = 48;

pub(super) const fn image_format(media_type: ImageMediaType) -> ImageFormat {
    match media_type {
        ImageMediaType::Png => ImageFormat::Png,
        ImageMediaType::Jpeg => ImageFormat::Jpeg,
        ImageMediaType::Webp => ImageFormat::Webp,
    }
}

impl ComposerAttachment {
    pub fn image(id: String, label: String, media_type: ImageMediaType, bytes: Vec<u8>) -> Self {
        let preview = Image::from_bytes(image_format(media_type), bytes.clone());
        Self {
            id,
            label,
            kind: "image".to_owned(),
            content: String::new(),
            byte_len: bytes.len(),
            image_media_type: Some(media_type),
            image_bytes: Some(bytes),
            image_preview: Some(Arc::new(preview)),
        }
    }

    pub(super) fn file(sent: AttachedFile<'_>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            label: sent.label.to_owned(),
            kind: sent.kind.to_owned(),
            content: sent.content.to_owned(),
            byte_len: sent.content.len(),
            image_media_type: None,
            image_bytes: None,
            image_preview: None,
        }
    }
}

fn decode_chip_thumbs(
    images: &[(ImageMediaType, Vec<u8>)],
    svg: &SvgRenderer,
) -> Vec<Arc<RenderImage>> {
    images
        .iter()
        .filter_map(|(mt, bytes)| {
            let decoded = Image::from_bytes(image_format(*mt), bytes.clone())
                .to_image_data(svg.clone())
                .ok()?;
            crate::browser::downscale_render_image(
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
    pub(crate) fn send_line_comment(
        &mut self,
        project_id: &str,
        chat_id: &str,
        place: &str,
        comment: &str,
        cx: &mut Context<Self>,
    ) {
        let message = line_comment_text(place, comment);
        self.reply_to_thread(project_id, chat_id, message, cx);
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

    pub(super) fn decode_thumbnails(
        &self,
        chat_key: String,
        chip_id: String,
        images: Vec<(ImageMediaType, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) {
        if images.is_empty() {
            return;
        }
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let thumbs = cx
                .background_executor()
                .spawn(async move { decode_chip_thumbs(&images, &svg) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(chip) = s
                    .composer_context_chips
                    .get_mut(&chat_key)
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

    pub(super) fn next_context_chip_id(&mut self) -> String {
        let id = self.next_chip_id;
        self.next_chip_id += 1;
        format!("chip-{id}")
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
        let id = self.next_context_chip_id();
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
                citation: None,
                dedupe_key: None,
            });
        self.decode_thumbnails(chip_chat, chip_id, decode_inputs, cx);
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

    pub fn upsert_citation_chip(
        &mut self,
        chat_key: &str,
        mut meta: ComposerCitationMeta,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        meta.quote = sanitize_multiline_bounded(&meta.quote, MAX_CITATION_QUOTE_BYTES);
        if meta.quote.trim().is_empty() {
            return None;
        }
        meta.comment = meta
            .comment
            .take()
            .map(|c| sanitize_multiline_bounded(&c, MAX_CITATION_COMMENT_BYTES))
            .filter(|c| !c.trim().is_empty());
        meta.source_label = meta
            .source_label
            .take()
            .map(|s| sanitize_single_line_bounded(&s, MAX_CITATION_LABEL_BYTES))
            .filter(|s| !s.trim().is_empty());
        let label = quote_preview(&meta.quote, CITATION_CHIP_PREVIEW_CHARS);
        let payload = format_citation_payload(&meta);
        if let Some(existing) = self
            .composer_context_chips
            .get_mut(chat_key)
            .and_then(|list| {
                list.iter_mut().find(|c| {
                    c.citation.as_ref().is_some_and(|m| {
                        m.source == meta.source
                            && m.message_id == meta.message_id
                            && m.artifact_id == meta.artifact_id
                            && m.quote == meta.quote
                            && m.occurrence == meta.occurrence
                            && m.source_label == meta.source_label
                    })
                })
            })
        {
            let id = existing.id.clone();
            existing.label = label;
            existing.payload = payload;
            existing.citation = Some(meta);
            cx.notify();
            return Some(id);
        }
        if !self.composer_context_chips.contains_key(chat_key)
            && self.composer_context_chips.len() >= MAX_DRAFT_CHATS
        {
            self.reject_draft_toast("Too many chats have pending context chips.", cx);
            return None;
        }
        if self
            .composer_context_chips
            .get(chat_key)
            .is_some_and(|l| l.len() >= MAX_CONTEXT_CHIPS)
        {
            self.reject_draft_toast("Maximum 8 citations reached.", cx);
            return None;
        }
        let id = self.next_context_chip_id();
        self.composer_context_chips
            .entry(chat_key.to_owned())
            .or_default()
            .push(ComposerContextChip {
                id: id.clone(),
                label,
                payload,
                details: Vec::new(),
                images: Vec::new(),
                thumbnails: Vec::new(),
                expanded: false,
                citation: Some(meta),
                dedupe_key: None,
            });
        cx.notify();
        Some(id)
    }

    pub fn update_citation_chip(
        &mut self,
        chat_key: &str,
        chip_id: &str,
        comment: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chip) = self
            .composer_context_chips
            .get_mut(chat_key)
            .and_then(|list| list.iter_mut().find(|c| c.id == chip_id))
        else {
            return false;
        };
        let Some(meta) = chip.citation.as_mut() else {
            return false;
        };
        meta.comment = comment
            .map(|c| sanitize_multiline_bounded(&c, MAX_CITATION_COMMENT_BYTES))
            .filter(|c| !c.trim().is_empty());
        chip.payload = format_citation_payload(meta);
        cx.notify();
        true
    }

    pub fn upsert_deduped_context_chip(
        &mut self,
        chat_key: &str,
        dedupe_key: String,
        label: String,
        payload: String,
        details: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(existing) = self
            .composer_context_chips
            .get_mut(chat_key)
            .and_then(|list| {
                list.iter_mut()
                    .find(|c| c.dedupe_key.as_deref() == Some(dedupe_key.as_str()))
            })
        {
            if existing.payload == payload && existing.label == label && existing.details == details
            {
                return false;
            }
            existing.label = label;
            existing.payload = payload;
            existing.details = details;
            cx.notify();
            return true;
        }
        if !self.composer_context_chips.contains_key(chat_key)
            && self.composer_context_chips.len() >= MAX_DRAFT_CHATS
        {
            return self.reject_draft_toast("Too many chats have pending context chips.", cx);
        }
        if self
            .composer_context_chips
            .get(chat_key)
            .is_some_and(|l| l.len() >= MAX_CONTEXT_CHIPS)
        {
            return self.reject_draft_toast("Context chip limit reached (max 8 per message).", cx);
        }
        let id = self.next_context_chip_id();
        self.composer_context_chips
            .entry(chat_key.to_owned())
            .or_default()
            .push(ComposerContextChip {
                id,
                label,
                payload,
                details,
                images: Vec::new(),
                thumbnails: Vec::new(),
                expanded: false,
                citation: None,
                dedupe_key: Some(dedupe_key),
            });
        cx.notify();
        true
    }

    pub fn clear_citation_chips(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        if retain_nonempty(&mut self.composer_context_chips, chat_key, |c| {
            if c.citation.is_some() {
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
        if self.composer_attachments.remove(chat_key).is_some() {
            cx.notify();
        }
        self.clear_context_chips(chat_key, cx);
    }

    pub fn clear_context_chips(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        if let Some(chips) = self.composer_context_chips.remove(chat_key) {
            for mut chip in chips {
                drop_chip_thumbnails(&mut chip, cx);
            }
            cx.notify();
        }
    }
}
