use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::{Uuid, Variant, Version};

use sage_acp_protocol::contract::has_unsafe_display_character;
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::{IMAGE_LABEL_BYTES, STORED_IMAGE_BYTES};

const MAX_OUTGOING_IMAGE_BYTES: u32 = STORED_IMAGE_BYTES as u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageAttachmentKind {
    #[serde(rename = "image")]
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageAttachedContext {
    pub kind: ImageAttachmentKind,
    pub artifact_id: String,
    pub media_type: ImageMediaType,
    pub width: u32,
    pub height: u32,
    pub byte_length: u32,
    pub sha256: String,
    pub label: String,
}

impl Serialize for ImageAttachedContext {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for ImageAttachedContext {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Self::deserialize(deserializer)?;
        let id = Uuid::parse_str(&value.artifact_id).map_err(de::Error::custom)?;
        let edge = 1..=2048;
        let valid = id.get_version() == Some(Version::Random)
            && id.get_variant() == Variant::RFC4122
            && id.to_string() == value.artifact_id
            && value.media_type != ImageMediaType::Webp
            && edge.contains(&value.width)
            && edge.contains(&value.height)
            && (1..=MAX_OUTGOING_IMAGE_BYTES).contains(&value.byte_length)
            && value.sha256.len() == 64
            && value
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && (1..=IMAGE_LABEL_BYTES).contains(&value.label.len())
            && !value.label.chars().any(has_unsafe_display_character);
        if !valid {
            return Err(de::Error::custom("invalid image attachment reference"));
        }
        Ok(value)
    }
}
