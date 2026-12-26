use sage_acp_core::MessageFields;
use sage_acp_protocol::{intent::ImageMediaType, lifecycle::ItemLifecycle};
use sage_images::admit::{ImageAdmitError, admit_image_parts};

use super::{AdapterEvent, Fields, StandardAcpTranslator, TranslationError};

impl StandardAcpTranslator {
    pub(super) fn image_event(
        &mut self,
        update: &Fields,
        content: &Fields,
    ) -> Result<AdapterEvent, TranslationError> {
        let linked = content.text("uri").is_some_and(|uri| !uri.is_empty());
        let admitted = content
            .text("mimeType")
            .filter(|_| !linked)
            .and_then(ImageMediaType::parse)
            .ok_or(ImageAdmitError::UnsupportedMediaType)
            .and_then(|media| admit_image_parts(media, content.text("data").unwrap_or("")));
        let payload = match admitted {
            Ok(payload) => payload,
            Err(reason) => {
                return self.unsupported("agent_message_content", reason.unsupported_summary());
            }
        };
        let external_key = self.external_key(update, "agent-image")?;
        let key = external_key.as_str().to_owned();
        self.admit_item(self.turn.image_keys.contains(&key))?;
        self.turn.image_keys.insert(key);
        Ok(AdapterEvent::item(
            external_key,
            ItemLifecycle::Completed,
            payload,
        ))
    }
}
