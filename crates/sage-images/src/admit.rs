use base64::{
    Engine as _,
    alphabet::STANDARD as STANDARD_ALPHABET,
    engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD},
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{
        IMAGE_BASE64_MAX, IMAGE_DECODED_BYTES_MAX, ImageMediaType, ImageSource, NormalizedPayload,
    },
};
use sage_core::limits::LIMITS;

/// Accepts stray bits in the last digit; the payload is encoded again anyway.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD_ALPHABET,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageAdmitError {
    MissingBytes,
    InvalidBase64,
    UnsupportedMediaType,
    Oversize,
}

impl ImageAdmitError {
    pub fn unsupported_summary(self) -> &'static str {
        match self {
            Self::MissingBytes => "Image payload is missing",
            Self::InvalidBase64 => "Image payload is not valid base64",
            Self::UnsupportedMediaType => "Image media type is not admitted",
            Self::Oversize => "Image exceeds the bounded size cap",
        }
    }
}

pub fn admit_image_data_url(url: &str) -> Result<NormalizedPayload, ImageAdmitError> {
    let (media_type, data) = split_data_url(url)?;
    admit_image_parts(media_type, data)
}

pub fn admit_image_parts(
    media_type: ImageMediaType,
    encoded: &str,
) -> Result<NormalizedPayload, ImageAdmitError> {
    let bytes = decode_std_base64(encoded)?;
    let matches_media = match media_type {
        ImageMediaType::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        ImageMediaType::Jpeg => bytes.starts_with(b"\xff\xd8\xff"),
        ImageMediaType::Webp => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
    };
    if !matches_media {
        return Err(ImageAdmitError::UnsupportedMediaType);
    }
    let payload = NormalizedPayload::Image {
        media_type,
        data: SafeText::new("imageData", STANDARD.encode(&bytes))
            .map_err(|_| ImageAdmitError::Oversize)?,
        source: ImageSource::Agent,
    };
    let stored = serde_json::to_vec(&payload).map_err(|_| ImageAdmitError::Oversize)?;
    if stored.len() > LIMITS.wire.normalized_item_bytes as usize {
        return Err(ImageAdmitError::Oversize);
    }
    Ok(payload)
}

pub fn image_data_url(
    media_type: ImageMediaType,
    data: &str,
) -> Result<SafeText<262144>, sage_acp_protocol::contract::ContractError> {
    SafeText::new(
        "dataUrl",
        format!("data:{};base64,{data}", media_type.as_str()),
    )
}

fn split_data_url(url: &str) -> Result<(ImageMediaType, &str), ImageAdmitError> {
    if url.is_empty() {
        return Err(ImageAdmitError::MissingBytes);
    }
    let (media_type, data) = url
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .and_then(|(media, data)| Some((ImageMediaType::parse(media)?, data)))
        .ok_or(ImageAdmitError::UnsupportedMediaType)?;
    if data.is_empty() {
        return Err(ImageAdmitError::MissingBytes);
    }
    Ok((media_type, data))
}

fn decode_std_base64(input: &str) -> Result<Vec<u8>, ImageAdmitError> {
    if input.is_empty() {
        return Err(ImageAdmitError::MissingBytes);
    }
    if input.len() > IMAGE_BASE64_MAX {
        return Err(ImageAdmitError::Oversize);
    }
    let bytes = LENIENT
        .decode(input)
        .map_err(|_| ImageAdmitError::InvalidBase64)?;
    if bytes.len() > IMAGE_DECODED_BYTES_MAX {
        return Err(ImageAdmitError::Oversize);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";

    #[test]
    fn image_admission_enforces_magic_bytes_data_urls_and_size_caps() {
        let admitted = admit_image_data_url(&format!("data:image/png;base64,{PNG_1X1}")).unwrap();
        assert!(matches!(
            admitted,
            NormalizedPayload::Image { media_type: ImageMediaType::Png, ref data, .. }
            if data.as_str() == PNG_1X1
        ));

        let samples = [
            (ImageMediaType::Png, b"\x89PNG\r\n\x1a\n".as_slice()),
            (ImageMediaType::Jpeg, b"\xff\xd8\xff\xe0".as_slice()),
            (ImageMediaType::Webp, b"RIFF\x04\0\0\0WEBP".as_slice()),
        ];
        for (actual, bytes) in samples {
            let encoded = STANDARD.encode(bytes);
            for (declared, _) in samples {
                let res = admit_image_parts(declared, &encoded);
                assert_eq!(res.is_ok(), declared == actual);
                if declared != actual {
                    assert_eq!(res, Err(ImageAdmitError::UnsupportedMediaType));
                }
            }
        }

        for rejected_url in [
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7",
            "https://example.com/x.png",
            "javascript:alert(1)",
            r"C:\tmp\x.png",
            "file:///tmp/x.png",
        ] {
            assert_eq!(
                admit_image_data_url(rejected_url),
                Err(ImageAdmitError::UnsupportedMediaType)
            );
        }

        assert_eq!(
            admit_image_data_url("data:image/png;base64,"),
            Err(ImageAdmitError::MissingBytes)
        );
        assert_eq!(
            admit_image_data_url("data:image/png;base64,!!!!"),
            Err(ImageAdmitError::InvalidBase64)
        );
        let oversize = STANDARD.encode(vec![0_u8; IMAGE_DECODED_BYTES_MAX + 1]);
        assert_eq!(
            admit_image_parts(ImageMediaType::Png, &oversize),
            Err(ImageAdmitError::Oversize)
        );
    }
}
