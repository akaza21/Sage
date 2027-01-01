use gpui::{Hsla, Rgba, rgb};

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

fn parse_weight(v: &str) -> u16 {
    match v.trim().to_ascii_lowercase().as_str() {
        "bold" | "bolder" => 700,
        "normal" => 400,
        s => s.parse::<u16>().map_or(500, |w| w.clamp(100, 900)),
    }
}

fn parse_anchor(v: &str) -> TextAnchor {
    match v.trim().to_ascii_lowercase().as_str() {
        "middle" => TextAnchor::Middle,
        "end" => TextAnchor::End,
        _ => TextAnchor::Start,
    }
}

fn parse_baseline(v: &str) -> TextBaseline {
    match v.trim().to_ascii_lowercase().as_str() {
        "middle" => TextBaseline::Middle,
        "central" => TextBaseline::Central,
        "hanging" | "text-before-edge" => TextBaseline::Hanging,
        _ => TextBaseline::Alphabetic,
    }
}

fn is_italic(v: &str) -> bool {
    v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique")
}

pub(super) fn parse_svg_len(raw: &str, em_base: f32) -> Option<f32> {
    let raw = raw.trim();
    let units = [
        ("em", em_base),
        ("EM", em_base),
        ("px", 1.0),
        ("PX", 1.0),
        ("pt", 96.0 / 72.0),
        ("PT", 96.0 / 72.0),
    ];
    let (number, unit) = units
        .into_iter()
        .find_map(|(name, px)| Some((raw.strip_suffix(name)?, px)))
        .unwrap_or((raw, 1.0));
    let length = number.trim().parse::<f32>().ok()? * unit;
    length.is_finite().then_some(length)
}

fn is_separator(c: char) -> bool {
    c.is_ascii_whitespace() || c == ','
}

fn parse_pure_translate(raw: &str) -> Option<(f32, f32)> {
    let (mut rest, mut moved) = (raw.trim_matches(is_separator), (0.0, 0.0));
    while !rest.is_empty() {
        let inside = rest.strip_prefix("translate")?.trim_start();
        let (inside, after) = inside.strip_prefix('(')?.split_once(')')?;
        let mut numbers = inside.split(is_separator).filter(|p| !p.is_empty());
        let x = numbers.next()?.parse::<f32>().ok()?;
        let y = numbers.next().map_or(Ok(0.0), str::parse::<f32>).ok()?;
        if numbers.next().is_some() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        moved = (moved.0 + x, moved.1 + y);
        rest = after.trim_start_matches(is_separator);
    }
    Some(moved)
}

pub(super) fn parse_svg_color(raw: &str) -> Option<Hsla> {
    let raw = raw.trim();
    if raw.starts_with('#') {
        return Rgba::try_from(raw).ok().map(Into::into);
    }
    if raw.eq_ignore_ascii_case("black") {
        return Some(gpui::black());
    }
    if raw.eq_ignore_ascii_case("white") {
        return Some(gpui::white());
    }
    let inside = raw.strip_prefix("rgba(").or(raw.strip_prefix("rgb("))?;
    let parts = inside
        .strip_suffix(')')?
        .split([',', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| part.trim().parse::<f32>().ok())
        .collect::<Option<Vec<f32>>>()?;
    let (&[r, g, b], alpha) = parts.split_first_chunk::<3>()?;
    let channel = |value: f32| u32::from(value.clamp(0.0, 255.0) as u8);
    let color = Hsla::from(rgb(channel(r) << 16 | channel(g) << 8 | channel(b)));
    match alpha {
        [] => Some(color),
        [alpha] => Some(color.opacity(*alpha)),
        _ => None,
    }
}

pub(super) fn find_close_tag(slice: &str, name: &str) -> Option<usize> {
    let pattern = format!("</{name}");
    let lower = slice.to_ascii_lowercase();
    lower.match_indices(&pattern).find_map(|(at, _)| {
        let after = at + pattern.len();
        let gap = lower[after..].find('>')?;
        let closes = lower[after..after + gap].trim().is_empty();
        closes.then_some(after + gap + 1)
    })
}

fn unescape_entity(entity: &str) -> Option<char> {
    if let Some(code) = entity.strip_prefix('#') {
        let hex = code.strip_prefix(['x', 'X']);
        let code = hex.map_or_else(|| code.parse(), |hex| u32::from_str_radix(hex, 16));
        return code.ok().and_then(char::from_u32);
    }
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

pub(super) fn plain_text(raw: &str) -> String {
    let mut pieces = raw.split('&');
    let mut text = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let entity = piece.split_once(';');
        if let Some((ch, after)) = entity.and_then(|(e, after)| Some((unescape_entity(e)?, after)))
        {
            text.push(ch);
            text.push_str(after);
        } else {
            text.push('&');
            text.push_str(piece);
        }
    }
    let words = text.split([' ', '\t', '\r', '\n']);
    let words = words.filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

pub(super) fn is_opaque_container(name: &str) -> bool {
    ["defs", "marker", "symbol", "clippath", "mask"]
        .iter()
        .any(|container| name.eq_ignore_ascii_case(container))
}

#[derive(Clone, Copy)]
struct Attrs<'a> {
    tag: &'a str,
    style: &'a str,
}

impl<'a> Attrs<'a> {
    fn of(tag: &'a str) -> Self {
        let style = extract_attr(tag, "style").unwrap_or_default();
        Self { tag, style }
    }

    fn in_style(self, key: &str) -> Option<&'a str> {
        self.style.split(';').find_map(|declaration| {
            let (name, value) = declaration.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case(key)
                .then_some(value.trim())
        })
    }

    fn get(self, key: &str) -> Option<&'a str> {
        self.in_style(key).or_else(|| extract_attr(self.tag, key))
    }

    fn number(self, key: &str) -> Option<f32> {
        self.get(key)?.trim().parse().ok()
    }

    fn is_hidden(self) -> bool {
        let is = |key, values: &[&str]| {
            self.get(key)
                .is_some_and(|value| values.iter().any(|v| value.eq_ignore_ascii_case(v)))
        };
        is("display", &["none"]) || is("visibility", &["hidden", "collapse"])
    }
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

#[derive(Clone, Copy)]
pub(super) struct GroupState {
    pub tx: f32,
    pub ty: f32,
    fallback: bool,
    pub edge_label: bool,
    default_color: Hsla,
    props: TextProps,
}

impl GroupState {
    pub(super) fn root(default_color: Hsla) -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            fallback: false,
            edge_label: false,
            default_color,
            props: TextProps {
                fs: DIAGRAM_NATURAL_FONT_PX,
                weight: 500,
                italic: false,
                anchor: TextAnchor::Start,
                baseline: TextBaseline::Alphabetic,
                color: default_color,
                opacity: 1.0,
            },
        }
    }

    pub(super) fn child(mut self, tag: &str) -> Self {
        let attrs = Attrs::of(tag);
        let moved = extract_attr(tag, "transform").map_or(Some((0.0, 0.0)), parse_pure_translate);
        let (dx, dy) = moved.unwrap_or_default();
        self.tx += dx;
        self.ty += dy;
        self.fallback |= moved.is_none()
            || attrs.is_hidden()
            || attrs
                .number("opacity")
                .is_some_and(|opacity| opacity < 0.999);
        self.edge_label |= extract_attr(tag, "class")
            .is_some_and(|class| class.split_ascii_whitespace().any(|c| c == "edgeLabel"));
        let props = &mut self.props;
        if let Some(opacity) = attrs.number("fill-opacity") {
            props.opacity *= opacity.clamp(0.0, 1.0);
        }
        if let Some(color) = attrs.get("fill").and_then(parse_svg_color) {
            props.color = color;
        }
        if let Some(size) = attrs
            .get("font-size")
            .and_then(|v| parse_svg_len(v, props.fs))
        {
            props.fs = size.max(1.0);
        }
        props.weight = attrs.get("font-weight").map_or(props.weight, parse_weight);
        props.italic = attrs.get("font-style").map_or(props.italic, is_italic);
        self
    }

    pub(super) fn text_props(&self, tag: &str) -> Option<TextProps> {
        let attrs = Attrs::of(tag);
        if self.fallback
            || attrs.is_hidden()
            || extract_attr(tag, "transform").is_some()
            || extract_attr(tag, "lengthadjust").is_some()
        {
            return None;
        }
        let mut props = self.read(attrs, self.props)?;
        if self.edge_label && attrs.in_style("fill").is_none() {
            props.color = self.default_color;
        }
        Some(props)
    }

    pub(super) fn span_props(&self, tag: &str, parent: TextProps) -> Option<TextProps> {
        self.read(Attrs::of(tag), parent)
    }

    fn read(&self, attrs: Attrs<'_>, base: TextProps) -> Option<TextProps> {
        Some(TextProps {
            fs: match attrs.get("font-size") {
                Some(size) => parse_svg_len(size, base.fs)?.max(1.0),
                None => base.fs,
            },
            weight: attrs.get("font-weight").map_or(base.weight, parse_weight),
            italic: attrs.get("font-style").map_or(base.italic, is_italic),
            anchor: attrs.get("text-anchor").map_or(base.anchor, parse_anchor),
            baseline: attrs
                .get("dominant-baseline")
                .map_or(base.baseline, parse_baseline),
            color: match attrs.get("fill") {
                Some(fill) => parse_svg_color(fill)?,
                None => base.color,
            },
            opacity: match attrs.get("fill-opacity") {
                Some(_) => self.props.opacity * attrs.number("fill-opacity")?.clamp(0.0, 1.0),
                None => base.opacity,
            },
        })
    }
}
