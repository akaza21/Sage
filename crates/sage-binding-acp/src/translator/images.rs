use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{intent::ImageMediaType, lifecycle::ItemLifecycle};
use sage_core::limits::LIMITS;
use sage_images::admit::{ImageAdmitError, admit_image_parts};

use super::{AdapterEvent, StandardAcpTranslator, TranslationError};

impl StandardAcpTranslator {
    pub(super) fn image_event(
        &mut self,
        update: &Map<String, Value>,
        content: &Map<String, Value>,
    ) -> Result<AdapterEvent, TranslationError> {
        if content.text("uri").is_some_and(|uri| !uri.is_empty()) {
            return self.rejected_image(ImageAdmitError::UnsupportedMediaType);
        }
        let media_type = content.text("mimeType").and_then(ImageMediaType::parse);
        let Some(media_type) = media_type else {
            return self.rejected_image(ImageAdmitError::UnsupportedMediaType);
        };
        let encoded = content.text("data").unwrap_or("");
        let payload = match admit_image_parts(media_type, encoded) {
            Ok(payload) => payload,
            Err(reason) => return self.rejected_image(reason),
        };
        let external_key = self.external_key(update, "agent-image")?;
        let key = external_key.as_str().to_owned();
        if !self.image_keys.contains(&key)
            && self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(TranslationError::ItemLimit);
        }
        self.image_keys.insert(key);
        Ok(AdapterEvent::Item {
            external_key,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload,
        })
    }

    fn rejected_image(&self, reason: ImageAdmitError) -> Result<AdapterEvent, TranslationError> {
        self.unsupported("agent_message_content", reason.unsupported_summary())
    }
}
