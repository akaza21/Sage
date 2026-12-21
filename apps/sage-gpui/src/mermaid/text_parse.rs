//! Stateless SVG scalar, transform, color, CSS style, whitespace, and XML entity parsers
//! for Mermaid `<text>` extraction (`DIAGRAM-FIT-2`).

use gpui::{Hsla, rgb};

use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::extract_attr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAnchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextBaseline {
    Alphabetic,
    Middle,
    Central,
    Hanging,
}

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

/// Collapses XML/SVG default whitespace (`\t`, `\r`, `\n`, consecutive ASCII spaces -> single
/// space, trimmed) matching `usvg`/`resvg` default `xml:space` semantics (`DF2-6`).
pub(super) fn collapse_svg_whitespace(raw: &str) -> String {
    raw.split([' ', '\t', '\r', '\n'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn is_opaque_container(name: &str) -> bool {
    name.eq_ignore_ascii_case("defs")
        || name.eq_ignore_ascii_case("marker")
        || name.eq_ignore_ascii_case("symbol")
        || name.eq_ignore_ascii_case("clippath")
        || name.eq_ignore_ascii_case("mask")
}

#[derive(Clone, Copy)]
pub(super) struct GroupState {
    pub tx: f32,
    pub ty: f32,
    pub fallback: bool,
    pub edge_label: bool,
    pub fill: Option<Hsla>,
    pub fill_opacity: f32,
    pub font_size: Option<f32>,
    pub font_weight: Option<u16>,
    pub italic: Option<bool>,
}

impl Default for GroupState {
    fn default() -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            fallback: false,
            edge_label: false,
            fill: None,
            fill_opacity: 1.0,
            font_size: None,
            font_weight: None,
            italic: None,
        }
    }
}

impl GroupState {
    pub(super) fn child(self, attrs: &str) -> Self {
        let style = extract_attr(attrs, "style").unwrap_or("");
        let get = |k: &str| style_prop(style, k).or_else(|| extract_attr(attrs, k));
        let (dx, dy, bad_tf) = extract_attr(attrs, "transform").map_or((0.0, 0.0, false), |tf| {
            parse_pure_translate(tf).map_or((0.0, 0.0, true), |(x, y)| (x, y, false))
        });
        let hidden = is_hidden_attrs(attrs, style);
        let group_translucent = get("opacity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .is_some_and(|o| o < 0.999);
        let edge_label = self.edge_label
            || extract_attr(attrs, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|t| t == "edgeLabel"));
        let fill_opacity = get("fill-opacity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map_or(self.fill_opacity, |o| {
                (self.fill_opacity * o.clamp(0.0, 1.0)).clamp(0.0, 1.0)
            });
        let base_fs = self.font_size.unwrap_or(DIAGRAM_NATURAL_FONT_PX);
        Self {
            tx: self.tx + dx,
            ty: self.ty + dy,
            fallback: self.fallback || bad_tf || hidden || group_translucent,
            edge_label,
            fill: get("fill")
                .and_then(|f| parse_svg_color(f, 1.0))
                .or(self.fill),
            fill_opacity,
            font_size: get("font-size")
                .and_then(|v| parse_svg_len(v, base_fs))
                .map(|s| s.max(1.0))
                .or(self.font_size),
            font_weight: get("font-weight").map(parse_weight).or(self.font_weight),
            italic: get("font-style")
                .map(|v| v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique"))
                .or(self.italic),
        }
    }
}

pub(super) fn is_hidden_attrs(attrs: &str, style: &str) -> bool {
    let get = |k: &str| style_prop(style, k).or_else(|| extract_attr(attrs, k));
    get("display").is_some_and(|v| v.eq_ignore_ascii_case("none"))
        || get("visibility")
            .is_some_and(|v| v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse"))
}

#[derive(Clone, Copy)]
pub(super) struct TextProps {
    pub fs: f32,
    pub weight: u16,
    pub italic: bool,
    pub anchor: TextAnchor,
    pub baseline: TextBaseline,
    pub color: Hsla,
    pub opacity: f32,
}

pub(super) fn parse_text_props(
    attrs: &str,
    parent: Option<TextProps>,
    grp: GroupState,
    def_col: Hsla,
) -> Option<TextProps> {
    let style = extract_attr(attrs, "style").unwrap_or("");
    let get = |k: &str| style_prop(style, k).or_else(|| extract_attr(attrs, k));
    let base_fs = parent.map_or(grp.font_size.unwrap_or(DIAGRAM_NATURAL_FONT_PX), |p| p.fs);
    let fs =
        get("font-size").map_or(Some(base_fs), |v| Some(parse_svg_len(v, base_fs)?.max(1.0)))?;
    let weight = get("font-weight").map_or_else(
        || parent.map_or(grp.font_weight.unwrap_or(500), |p| p.weight),
        parse_weight,
    );
    let italic = get("font-style").map_or_else(
        || parent.map_or(grp.italic.unwrap_or(false), |p| p.italic),
        |v| v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique"),
    );
    let anchor = get("text-anchor").map_or_else(
        || parent.map_or(TextAnchor::Start, |p| p.anchor),
        parse_anchor,
    );
    let baseline = get("dominant-baseline").map_or_else(
        || parent.map_or(TextBaseline::Alphabetic, |p| p.baseline),
        parse_baseline,
    );
    let elem_op = get("fill-opacity").map_or(Some(1.0), |v| {
        v.trim().parse::<f32>().ok().map(|o| o.clamp(0.0, 1.0))
    })?;
    let opacity = parent.map_or((grp.fill_opacity * elem_op).clamp(0.0, 1.0), |p| {
        if get("fill-opacity").is_some() {
            (grp.fill_opacity * elem_op).clamp(0.0, 1.0)
        } else {
            p.opacity
        }
    });
    let color = if let Some(sf) = style_prop(style, "fill") {
        parse_svg_color(sf, opacity)?
    } else if grp.edge_label && parent.is_none() {
        Hsla {
            a: (def_col.a * opacity).clamp(0.0, 1.0),
            ..def_col
        }
    } else if let Some(af) = extract_attr(attrs, "fill") {
        parse_svg_color(af, opacity)?
    } else if let Some(p) = parent {
        let ba = if p.opacity > 0.0 {
            p.color.a / p.opacity
        } else {
            p.color.a
        };
        Hsla {
            a: (ba * opacity).clamp(0.0, 1.0),
            ..p.color
        }
    } else if let Some(gf) = grp.fill {
        Hsla {
            a: (gf.a * opacity).clamp(0.0, 1.0),
            ..gf
        }
    } else {
        Hsla {
            a: (def_col.a * opacity).clamp(0.0, 1.0),
            ..def_col
        }
    };
    Some(TextProps {
        fs,
        weight,
        italic,
        anchor,
        baseline,
        color,
        opacity,
    })
}
