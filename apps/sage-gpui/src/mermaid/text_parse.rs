//! Stateless SVG scalar, transform, color, CSS style, and XML entity parsers for `text_extract`.

use gpui::{Hsla, rgb};

use super::{TextAnchor, TextBaseline};

pub(super) fn parse_weight(v: &str) -> u16 {
    match v.trim().to_ascii_lowercase().as_str() {
        "bold" | "bolder" => 700,
        "normal" => 400,
        s => s.parse::<u16>().map_or(500, |w| w.clamp(100, 900)),
    }
}

pub(super) fn parse_anchor(v: &str) -> TextAnchor {
    match v.trim().to_ascii_lowercase().as_str() {
        "middle" => TextAnchor::Middle,
        "end" => TextAnchor::End,
        _ => TextAnchor::Start,
    }
}

pub(super) fn parse_baseline(v: &str) -> TextBaseline {
    match v.trim().to_ascii_lowercase().as_str() {
        "middle" => TextBaseline::Middle,
        "central" => TextBaseline::Central,
        "hanging" | "text-before-edge" => TextBaseline::Hanging,
        _ => TextBaseline::Alphabetic,
    }
}

pub(super) fn parse_svg_len(raw: &str, em_base: f32) -> Option<f32> {
    let s = raw.trim();
    let (num, mult) = if let Some(n) = s.strip_suffix("em").or_else(|| s.strip_suffix("EM")) {
        (n, em_base)
    } else if let Some(n) = s.strip_suffix("px").or_else(|| s.strip_suffix("PX")) {
        (n, 1.0)
    } else if let Some(n) = s.strip_suffix("pt").or_else(|| s.strip_suffix("PT")) {
        (n, 96.0 / 72.0)
    } else {
        (s, 1.0)
    };
    let v = num.trim().parse::<f32>().ok()? * mult;
    v.is_finite().then_some(v)
}

pub(super) fn parse_pure_translate(raw: &str) -> Option<(f32, f32)> {
    let (mut rest, mut sx, mut sy) = (raw.trim(), 0.0f32, 0.0f32);
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        let inside = rest
            .strip_prefix("translate")?
            .trim_start()
            .strip_prefix('(')?;
        let close = inside.find(')')?;
        let mut n = inside[..close]
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|p| !p.is_empty());
        let tx = n.next()?.parse::<f32>().ok()?;
        let ty = n.next().map_or(Ok(0.0), str::parse::<f32>).ok()?;
        if n.next().is_some() || !tx.is_finite() || !ty.is_finite() {
            return None;
        }
        sx += tx;
        sy += ty;
        rest = &inside[close + 1..];
    }
    Some((sx, sy))
}

pub(super) fn parse_svg_color(raw: &str, opacity: f32) -> Option<Hsla> {
    let s = raw.trim();
    let hex2 = |h: &str| u8::from_str_radix(h, 16).ok();
    let (r, g, b, ba) = match s.to_ascii_lowercase().as_str() {
        "none" | "transparent" => return None,
        "black" => (0u8, 0u8, 0u8, 1.0f32),
        "white" => (255, 255, 255, 1.0),
        _ if s.starts_with('#') => match &s[1..] {
            h if h.len() == 3 => (
                hex2(&h[0..1])? * 17,
                hex2(&h[1..2])? * 17,
                hex2(&h[2..3])? * 17,
                1.0,
            ),
            h if h.len() == 6 => (hex2(&h[0..2])?, hex2(&h[2..4])?, hex2(&h[4..6])?, 1.0),
            h if h.len() == 8 => (
                hex2(&h[0..2])?,
                hex2(&h[2..4])?,
                hex2(&h[4..6])?,
                f32::from(hex2(&h[6..8])?) / 255.0,
            ),
            _ => return None,
        },
        _ if (s.starts_with("rgb(") || s.starts_with("rgba(")) && s.ends_with(')') => {
            let p: Vec<&str> = s[s.find('(')? + 1..s.len() - 1]
                .split([',', ' '])
                .filter(|x| !x.is_empty())
                .collect();
            if p.len() != 3 && p.len() != 4 {
                return None;
            }
            let ch = |v: &str| {
                v.trim()
                    .parse::<f32>()
                    .ok()
                    .map(|n| n.clamp(0.0, 255.0) as u8)
            };
            let a = p
                .get(3)
                .map_or(Ok(1.0), |v| v.trim().parse::<f32>())
                .ok()?
                .clamp(0.0, 1.0);
            (ch(p[0])?, ch(p[1])?, ch(p[2])?, a)
        }
        _ => return None,
    };
    let mut color: Hsla = rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into();
    color.a = (ba * opacity).clamp(0.0, 1.0);
    Some(color)
}

pub(super) fn style_prop<'a>(style: &'a str, key: &str) -> Option<&'a str> {
    style.split(';').find_map(|d| {
        let (k, v) = d.split_once(':')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim())
    })
}

pub(super) fn find_close_tag(slice: &str, name: &str) -> Option<usize> {
    let (pat, lower, mut pos) = (format!("</{name}"), slice.to_ascii_lowercase(), 0usize);
    while let Some(rel) = lower[pos..].find(&pat) {
        let after = pos + rel + pat.len();
        if let Some(gt) = lower
            .get(after..)
            .and_then(|r| r.find('>').filter(|&g| r[..g].trim().is_empty()))
        {
            return Some(after + gt + 1);
        }
        pos = after;
    }
    None
}

pub(super) fn skip_xml_special(rest: &str, start: usize) -> Option<Option<usize>> {
    [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
        .into_iter()
        .find_map(|(p, e)| {
            rest.strip_prefix(p)
                .map(|a| a.find(e).map(|i| start + p.len() + i + e.len()))
        })
}

pub(super) fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let (mut out, mut pos) = (String::with_capacity(raw.len()), 0usize);
    while let Some(rel) = raw[pos..].find('&') {
        out.push_str(&raw[pos..pos + rel]);
        let rest = &raw[pos + rel + 1..];
        let decoded = rest.find(';').and_then(|semi| {
            let ent = &rest[..semi];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            }?;
            Some((ch, semi + 1))
        });
        if let Some((ch, adv)) = decoded {
            out.push(ch);
            pos += rel + 1 + adv;
        } else {
            out.push('&');
            pos += rel + 1;
        }
    }
    out.push_str(&raw[pos..]);
    out
}
