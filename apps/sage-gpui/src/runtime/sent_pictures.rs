use std::collections::VecDeque;
use std::sync::Mutex;

use sage_acp_core::PromptImages;
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::error::{AppError, AppResult};

use super::BackendRuntime;
use super::attachment_names::content_hash_hex;

const KEPT_ORIGINALS: usize = 8;

pub type Picture = (ImageMediaType, Vec<u8>);

#[derive(Default)]
pub(super) struct SentOriginals(Mutex<VecDeque<(String, Picture)>>);

impl SentOriginals {
    pub(super) fn keep(&self, images: &PromptImages) {
        let Ok(mut kept) = self.0.lock() else {
            return;
        };
        for image in images.0.iter() {
            let Some((_, copy)) = image.preview().filter(|(_, copy)| *copy != image.bytes) else {
                continue;
            };
            let key = content_hash_hex(copy);
            kept.retain(|(known, _)| *known != key);
            if kept.len() >= KEPT_ORIGINALS {
                kept.pop_front();
            }
            kept.push_back((key, (image.media_type, image.bytes.clone())));
        }
    }

    fn of(&self, copy: &[u8]) -> Option<Picture> {
        let key = content_hash_hex(copy);
        let kept = self.0.lock().ok()?;
        kept.iter()
            .find(|(known, _)| *known == key)
            .map(|(_, original)| original.clone())
    }
}

impl BackendRuntime {
    pub fn pictures_sent_with_turn(
        &self,
        session_id: &str,
        turn_id: &str,
    ) -> AppResult<Vec<Picture>> {
        let gone = || {
            AppError::InvalidRequest(
                "Sage no longer has a picture of this message in full size, so it was not sent. \
                 Attach the picture again and send the message."
                    .into(),
            )
        };
        sage_acp_store::pictures_sent_with_turn(&self.inner.database, session_id, turn_id)
            .map_err(|_| gone())?
            .into_iter()
            .map(|sent| {
                let original = self.inner.sent_originals.of(&sent.bytes);
                let whole = (!sent.may_be_reduced).then_some((sent.media_type, sent.bytes));
                original.or(whole).ok_or_else(gone)
            })
            .collect()
    }
}
