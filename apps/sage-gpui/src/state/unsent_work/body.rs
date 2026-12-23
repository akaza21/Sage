use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::Image;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::ImageMediaType;
use serde_json::{Value, json};

use crate::state::composer_chips::image_format;
use crate::state::{
    CitationSource, ComposerAttachment, ComposerCitationMeta, ComposerContextChip, QueuedPrompt,
};

type RawImage = (ImageMediaType, Vec<u8>);

pub(super) fn sending(since: i64, queue_id: Option<u64>) -> String {
    json!({ "since": since, "queued": queue_id }).to_string()
}

pub(super) fn read_sending(body: &str) -> Option<(i64, Option<u64>)> {
    let body: Value = serde_json::from_str(body).ok()?;
    Some((body["since"].as_i64()?, body["queued"].as_u64()))
}

pub(super) fn queued(queued: &QueuedPrompt) -> String {
    json!({
        "text": queued.text,
        "plan": queued.plan_mode,
        "harness": queued.harness_id,
        "model": queued.model_id,
        "effort": queued.effort,
        "images": images(&queued.images),
    })
    .to_string()
}

pub(super) fn read_queued(body: &str) -> Option<QueuedPrompt> {
    let body: Value = serde_json::from_str(body).ok()?;
    Some(QueuedPrompt {
        id: 0,
        text: text(&body["text"])?,
        plan_mode: body["plan"].as_bool().unwrap_or_default(),
        access_mode: SessionAccessMode::ReadOnly,
        harness_id: text(&body["harness"]),
        model_id: text(&body["model"]),
        effort: text(&body["effort"]),
        images: read_images(&body["images"]),
        steering: false,
        held: true,
    })
}

pub(super) fn extras(attachments: &[ComposerAttachment], chips: &[ComposerContextChip]) -> String {
    let attachments: Vec<_> = attachments
        .iter()
        .map(|attachment| {
            json!({
                "label": attachment.label,
                "kind": attachment.kind,
                "content": attachment.content,
                "size": attachment.byte_len,
                "image": attachment.image_media_type.zip(attachment.image_bytes.as_ref())
                    .map(|(media_type, bytes)| image(media_type, bytes)),
            })
        })
        .collect();
    let chips: Vec<_> = chips
        .iter()
        .map(|chip| {
            json!({
                "label": chip.label,
                "payload": chip.payload,
                "details": chip.details,
                "images": images(&chip.images),
                "dedupe": chip.dedupe_key,
                "citation": chip.citation.as_ref().map(|citation| json!({
                    "artifact": citation.source == CitationSource::Artifact,
                    "quote": citation.quote,
                    "comment": citation.comment,
                    "source": citation.source_label,
                    "message": citation.message_id,
                    "artifact_id": citation.artifact_id,
                    "occurrence": citation.occurrence,
                })),
            })
        })
        .collect();
    json!({ "attachments": attachments, "chips": chips }).to_string()
}

pub(super) fn read_extras(body: &str) -> (Vec<ComposerAttachment>, Vec<ComposerContextChip>) {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    let list = |name: &str| body[name].as_array().into_iter().flatten();
    (
        list("attachments").filter_map(read_attachment).collect(),
        list("chips").filter_map(read_chip).collect(),
    )
}

fn read_attachment(saved: &Value) -> Option<ComposerAttachment> {
    let (image_media_type, image_bytes) = read_image(&saved["image"]).unzip();
    Some(ComposerAttachment {
        id: String::new(),
        label: text(&saved["label"])?,
        kind: text(&saved["kind"])?,
        content: text(&saved["content"])?,
        byte_len: saved["size"].as_u64()? as usize,
        image_preview: image_media_type
            .zip(image_bytes.clone())
            .map(|(media_type, bytes)| {
                Arc::new(Image::from_bytes(image_format(media_type), bytes))
            }),
        image_media_type,
        image_bytes,
    })
}

fn read_chip(saved: &Value) -> Option<ComposerContextChip> {
    let details = saved["details"].as_array().into_iter().flatten();
    Some(ComposerContextChip {
        id: String::new(),
        label: text(&saved["label"])?,
        payload: text(&saved["payload"])?,
        details: details.filter_map(text).collect(),
        images: read_images(&saved["images"]),
        thumbnails: Vec::new(),
        expanded: false,
        citation: read_citation(&saved["citation"]),
        dedupe_key: text(&saved["dedupe"]),
    })
}

fn read_citation(saved: &Value) -> Option<ComposerCitationMeta> {
    Some(ComposerCitationMeta {
        source: if saved["artifact"].as_bool()? {
            CitationSource::Artifact
        } else {
            CitationSource::Transcript
        },
        quote: text(&saved["quote"])?,
        comment: text(&saved["comment"]),
        source_label: text(&saved["source"]),
        message_id: text(&saved["message"]),
        artifact_id: text(&saved["artifact_id"]),
        occurrence: saved["occurrence"].as_u64()? as usize,
        anchor_pos: None,
        anchor_scroll_y: None,
    })
}

fn text(saved: &Value) -> Option<String> {
    saved.as_str().map(str::to_owned)
}

fn image(media_type: ImageMediaType, bytes: &[u8]) -> Value {
    json!([media_type, STANDARD.encode(bytes)])
}

fn images(images: &[RawImage]) -> Vec<Value> {
    images
        .iter()
        .map(|(media_type, bytes)| image(*media_type, bytes))
        .collect()
}

fn read_image(saved: &Value) -> Option<RawImage> {
    let media_type = serde_json::from_value(saved[0].clone()).ok()?;
    Some((media_type, STANDARD.decode(saved[1].as_str()?).ok()?))
}

fn read_images(saved: &Value) -> Vec<RawImage> {
    let saved = saved.as_array().into_iter().flatten();
    saved.filter_map(read_image).collect()
}
