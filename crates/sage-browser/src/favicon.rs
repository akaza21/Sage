use base64::{Engine, engine::general_purpose::STANDARD};

pub const MAX_FAVICON_BYTES: usize = 32 * 1024;

pub(crate) fn admitted_data_url(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 45 || bytes.len() > MAX_FAVICON_BYTES {
        return None;
    }
    if &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || &bytes[8..16] != b"\0\0\0\rIHDR"
        || &bytes[bytes.len() - 12..] != b"\0\0\0\0IEND\xaeB`\x82"
    {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png() -> Vec<u8> {
        let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10];
        bytes.extend_from_slice(&[0, 0, 0, 13, 73, 72, 68, 82]);
        bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]);
        bytes
    }

    #[test]
    fn png_favicon_is_bounded_and_encoded_as_an_image_data_url() {
        let png = sample_png();
        let url = admitted_data_url(&png).unwrap();
        assert!(url.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert!(url.ends_with("AAAAAElFTkSuQmCC"));
        assert!(admitted_data_url(&vec![0; MAX_FAVICON_BYTES + 1]).is_none());
        assert!(admitted_data_url(b"<svg onload=alert(1)>").is_none());
    }
}
