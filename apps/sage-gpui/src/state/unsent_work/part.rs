use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use super::{ATTACHMENT, Body, CHIP, QUEUED, body};
use crate::state::{ComposerAttachment, ComposerContextChip, QueuedPrompt};

pub(super) enum Part<'a> {
    Text(Cow<'a, str>),
    Attachment(&'a ComposerAttachment),
    Chip(&'a ComposerContextChip),
    Queued(&'a QueuedPrompt),
    QueuedImage(&'a body::RawImage),
    Sending(i64, Vec<String>),
}

impl Part<'_> {
    pub(super) fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Text(text) => text.hash(&mut hasher),
            Self::Chip(chip) => chip.payload.hash(&mut hasher),
            Self::Sending(since, _) => since.hash(&mut hasher),
            Self::Attachment(_) | Self::Queued(_) | Self::QueuedImage(_) => {}
        }
        hasher.finish()
    }

    pub(super) fn body(self) -> Body {
        match self {
            Self::Text(text) => {
                let text = text.into_owned();
                Box::new(move || text)
            }
            Self::Attachment(attachment) => {
                let attachment = attachment.clone();
                Box::new(move || body::attachment(&attachment))
            }
            Self::Chip(chip) => {
                let chip = chip.clone();
                Box::new(move || body::chip(&chip))
            }
            Self::Queued(queued) => {
                let text = body::queued(queued);
                Box::new(move || text)
            }
            Self::QueuedImage(image) => {
                let image = image.clone();
                Box::new(move || body::queued_image(&image))
            }
            Self::Sending(since, parts) => Box::new(move || body::sending(since, &parts)),
        }
    }
}

pub(super) fn queued_part(queue_id: u64) -> String {
    format!("{QUEUED}{queue_id}")
}

pub(super) fn is_part_of(part: &str, queued: &str) -> bool {
    let rest = part.strip_prefix(queued);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

pub(super) fn add_queued<'a>(queued: &'a QueuedPrompt, add: &mut impl FnMut(String, Part<'a>)) {
    let name = queued_part(queued.id);
    for (index, image) in queued.images.iter().enumerate() {
        add(format!("{name}:{index}"), Part::QueuedImage(image));
    }
    add(name, Part::Queued(queued));
}

pub(super) fn add_extras<'a>(
    attachments: impl IntoIterator<Item = &'a ComposerAttachment>,
    chips: impl IntoIterator<Item = &'a ComposerContextChip>,
    add: &mut impl FnMut(String, Part<'a>),
) {
    for attachment in attachments {
        let part = format!("{ATTACHMENT}{}", attachment.id);
        add(part, Part::Attachment(attachment));
    }
    for chip in chips {
        add(format!("{CHIP}{}", chip.id), Part::Chip(chip));
    }
}
