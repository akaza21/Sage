//! Reads an image's pixel size from its header bytes.

use gpui::ImageFormat;

pub(crate) fn image_dimensions(format: ImageFormat, b: &[u8]) -> Option<(u32, u32)> {
    match format {
        ImageFormat::Svg => parse_svg_dims(b),
        ImageFormat::Png if b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n") => {
            let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            (w > 0 && h > 0).then_some((w, h))
        }
        ImageFormat::Gif
            if b.len() >= 10 && (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) =>
        {
            let w = u32::from(u16::from_le_bytes([b[6], b[7]]));
            let h = u32::from(u16::from_le_bytes([b[8], b[9]]));
            (w > 0 && h > 0).then_some((w, h))
        }
        ImageFormat::Jpeg if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 => parse_jpeg_dims(b),
        ImageFormat::Webp if b.len() >= 30 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" => {
            parse_webp_dims(b)
        }
        _ => None,
    }
}

fn parse_jpeg_dims(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 <= b.len() && b[i] == 0xFF {
        while b.get(i) == Some(&0xFF) {
            i += 1;
        }
        let marker = *b.get(i)?;
        i += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        let seg_len = usize::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
        if seg_len < 2 || i + seg_len > b.len() {
            return None;
        }
        if matches!(marker, 0xC0..=0xC3) && seg_len >= 7 {
            let h = u32::from(u16::from_be_bytes([b[i + 3], b[i + 4]]));
            let w = u32::from(u16::from_be_bytes([b[i + 5], b[i + 6]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += seg_len;
    }
    None
}

fn parse_webp_dims(b: &[u8]) -> Option<(u32, u32)> {
    match &b[12..16] {
        b"VP8X" if b.len() >= 30 => {
            let w = 1 + u32::from_le_bytes([b[24], b[25], b[26], 0]);
            let h = 1 + u32::from_le_bytes([b[27], b[28], b[29], 0]);
            Some((w, h))
        }
        b"VP8 " if b.len() >= 30 => {
            let w = u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3FFF);
            (w > 0 && h > 0).then_some((w, h))
        }
        b"VP8L" if b.len() >= 25 => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
}

fn parse_svg_dims(b: &[u8]) -> Option<(u32, u32)> {
    let mut s = std::str::from_utf8(b).ok()?;
    let tag = loop {
        let r = &s[s.find('<')?..];
        let h = r.as_bytes();
        if let Some(c) = r.strip_prefix("<!--") {
            s = &c[c.find("-->")? + 3..];
        } else if h.len() >= 5
            && h[..4].eq_ignore_ascii_case(b"<svg")
            && (h[4].is_ascii_whitespace() || matches!(h[4], b'>' | b'/'))
        {
            break &r[4..r.find('>')?];
        } else {
            s = &r[1..];
        }
    };
    let fin = |v: &str| v.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let num = |v: &str| {
        fin(v)
            .filter(|&n| n > 0.0 && n <= u32::MAX as f64)
            .map(|n| n.round().max(1.0) as u32)
    };
    let (mut w_attr, mut h_attr, mut vb_attr) = (None, None, None);
    let mut t = tag;
    while let Some((lhs, rhs)) = t.split_once('=') {
        let sep = |c: char| c.is_ascii_whitespace() || c == '/';
        let k = lhs.trim_end().rsplit(sep).next().unwrap_or("");
        let r = rhs.trim_start();
        let Some(q @ ('"' | '\'')) = r.chars().next() else {
            t = r;
            continue;
        };
        let Some((v, tail)) = r[1..].split_once(q) else {
            break;
        };
        match k.to_ascii_lowercase().as_str() {
            "width" => w_attr = Some(v.trim()),
            "height" => h_attr = Some(v.trim()),
            "viewbox" => vb_attr = Some(v.trim()),
            _ => {}
        }
        t = tail;
    }
    let px = |v: &str| {
        let s = v.to_ascii_lowercase();
        num(s.strip_suffix("px").unwrap_or(&s))
    };
    if let (Some(w), Some(h)) = (w_attr.and_then(px), h_attr.and_then(px)) {
        return Some((w, h));
    }
    let mut it = vb_attr?
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    let _ = (fin(it.next()?)?, fin(it.next()?)?);
    let (w, h) = (num(it.next()?)?, num(it.next()?)?);
    it.next().is_none().then_some((w, h))
}
