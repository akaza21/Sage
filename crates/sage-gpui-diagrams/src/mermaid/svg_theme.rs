use std::fmt::Write as _;

use gpui::{Hsla, hsla};
use sage_workbench_store::UiTheme;

use super::svg_safe::{extract_attr, without_attrs};
use sage_gpui_core::theme::{ACCENT_SWATCHES, SagePalette, active_dark_preset, format_rgb_hex};

pub(super) const DIAGRAM_CANVAS_BG: &str = "transparent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramThemeHex {
    pub node_fill: String,
    pub node_border: String,
    pub text: String,
    pub edge: String,
    pub edge_label_bg: String,
    pub secondary: String,
    pub cluster: String,
    pub accent: String,
    pub pie: [String; 12],
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    format_rgb_hex(channel(rgb.r) << 16 | channel(rgb.g) << 8 | channel(rgb.b))
}

fn distinct_pie_palette(p: &SagePalette, dark: bool) -> [String; 12] {
    let (sat, lit) = if dark { (0.62, 0.62) } else { (0.65, 0.44) };
    let swatches = [0, 2, 4, 5, 3, 1].into_iter().map(|swatch| {
        let swatch = &ACCENT_SWATCHES[swatch];
        if dark {
            swatch.dark_hex
        } else {
            swatch.light_hex
        }
        .to_owned()
    });
    let hues = [192.0, 24.0, 155.0, 318.0, 84.0, 210.0, 350.0].into_iter();
    let hues = hues.map(|hue| hsla_to_hex(hsla(hue / 360.0, sat, lit, 1.0)));
    let mut picked = vec![hsla_to_hex(p.accent)];
    for color in swatches.chain(hues) {
        if !picked
            .iter()
            .any(|taken| taken.eq_ignore_ascii_case(&color))
        {
            picked.push(color);
        }
    }
    std::array::from_fn(|i| picked[i].clone())
}

pub fn diagram_theme_hex(dark: bool) -> DiagramThemeHex {
    let theme = if dark { UiTheme::Dark } else { UiTheme::Light };
    let p = SagePalette::for_theme_and_preset(theme, active_dark_preset());
    DiagramThemeHex {
        node_fill: hsla_to_hex(p.subcard),
        node_border: hsla_to_hex(p.hairline_strong),
        text: hsla_to_hex(p.text_primary),
        edge: hsla_to_hex(p.text_secondary),
        edge_label_bg: hsla_to_hex(p.card),
        secondary: hsla_to_hex(p.row_selected),
        cluster: hsla_to_hex(p.input_bg),
        accent: hsla_to_hex(p.accent),
        pie: distinct_pie_palette(&p, dark),
    }
}

fn as_label_background(rect: &str) -> String {
    let bare = ["stroke", "stroke-opacity", "stroke-width", "fill-opacity"];
    let rect = without_attrs(rect, &bare);
    let rect = if rect.contains("class=\"") {
        rect.replacen("class=\"", "class=\"edgeLabelBg ", 1)
    } else {
        rect.replacen("<rect ", "<rect class=\"edgeLabelBg\" ", 1)
    };
    rect.replacen("/>", " fill-opacity=\"0.98\" stroke=\"none\"/>", 1)
}

fn is_node_rect(rect: &str, theme: &DiagramThemeHex) -> bool {
    !rect.contains("class=")
        && [
            ("rx", "3"),
            ("ry", "3"),
            ("fill", &theme.node_fill),
            ("stroke", &theme.node_border),
        ]
        .iter()
        .all(|(name, value)| rect.contains(&format!("{name}=\"{value}\"")))
}

fn with_text_weight(svg: &str) -> String {
    let mut parts = svg.split("<text ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("<text ");
        let mut rest = part;
        if let Some((attrs, _)) = part.split_once('>')
            && !attrs.contains("font-weight=")
        {
            let attrs = attrs.strip_suffix('/').unwrap_or(attrs);
            out.push_str(attrs);
            out.push_str(" font-weight=\"500\"");
            rest = &part[attrs.len()..];
        }
        out.push_str(rest);
    }
    out
}

fn opens_group(rest: &str) -> bool {
    rest.strip_prefix("<g")
        .is_some_and(|after| after.starts_with([' ', '>', '/']))
}

fn group_len(svg: &str) -> Option<usize> {
    let mut depth = 0usize;
    svg.match_indices('<').find_map(|(at, _)| {
        if opens_group(&svg[at..]) {
            depth += 1;
        } else if svg[at..].starts_with("</g>") {
            depth -= 1;
            return (depth == 0).then_some(at + "</g>".len());
        }
        None
    })
}

fn hoist_edge_labels(svg: &str, theme: &DiagramThemeHex) -> String {
    let Some(close) = svg.rfind("</svg>") else {
        return svg.to_owned();
    };
    let (mut rest, tail) = svg.split_at(close);
    let mut kept = String::with_capacity(svg.len());
    let mut hoisted = String::new();
    let mut moved_groups = Vec::new();
    while let Some(at) = rest.find('<') {
        kept.push_str(&rest[..at]);
        rest = &rest[at..];
        let is_moved = moved_groups.contains(&true);
        let mut len = rest.find('>').map_or(rest.len(), |end| end + 1);
        let tag = &rest[..len];
        if opens_group(rest) {
            if !is_moved
                && rest.starts_with("<g class=\"edgeLabel\"")
                && let Some(group) = group_len(rest)
            {
                hoisted.push_str(&rest[..group]);
                rest = &rest[group..];
                continue;
            }
            if !tag.ends_with("/>") {
                moved_groups.push(tag.contains("transform="));
            }
            kept.push_str(tag);
        } else if rest.starts_with("</g>") {
            moved_groups.pop();
            kept.push_str(tag);
        } else if rest.starts_with("<rect ")
            && let Some(end) = rest.find("/>")
        {
            len = end + "/>".len();
            let rect = &rest[..len];
            if rect.contains("data-label-kind=") {
                let target = if is_moved { &mut kept } else { &mut hoisted };
                target.push_str(&as_label_background(rect));
            } else if is_node_rect(rect, theme) {
                let rect = rect.replacen("rx=\"3\"", "rx=\"8\"", 1);
                kept.push_str(&rect.replacen("ry=\"3\"", "ry=\"8\"", 1));
            } else {
                kept.push_str(rect);
            }
        } else {
            kept.push_str(tag);
        }
        rest = &rest[len..];
    }
    kept.extend([rest, &hoisted, tail]);
    with_text_weight(&kept)
}

fn draw_people(svg: &str, color: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find("<image") {
        let image = &rest[at..];
        let ends = ["/>", "</image>"];
        let ends = ends.map(|end| image.find(end).map(|at| at + end.len()));
        let Some(len) = ends[0].or(ends[1]) else {
            break;
        };
        out.push_str(&rest[..at]);
        rest = &image[len..];
        let sides = ["x", "y", "width", "height"];
        let sides = sides.map(|side| {
            extract_attr(&image[..len], side)?
                .trim()
                .parse::<f32>()
                .ok()
        });
        if let [Some(x), Some(y), Some(w), Some(h)] = sides
            && w > 4.0
            && h > 4.0
        {
            let (center, head) = (x + w * 0.5, (w.min(h) * 0.22).max(2.5));
            let (left, right) = (center - w * 0.38, center + w * 0.38);
            let (neck, top, bottom) = (y + h * 0.30, y + h * 0.56, y + h * 0.92);
            _ = write!(
                out,
                "<g class=\"c4-person-icon\"><circle cx=\"{center:.1}\" cy=\"{neck:.1}\" r=\"{head:.1}\" fill=\"{color}\"/><path d=\"M{left:.1},{bottom:.1} C{left:.1},{top:.1} {right:.1},{top:.1} {right:.1},{bottom:.1} Z\" fill=\"{color}\"/></g>",
            );
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn inject_mermaid_theme_css(svg: &str, dark: bool) -> String {
    let t = diagram_theme_hex(dark);
    let Some((tag, body)) = svg.split_once('>') else {
        return svg.to_owned();
    };
    let themed = format!(
        "{tag}><style>.node rect{{fill:{};stroke:{};}}marker path,marker polygon{{fill:{edge};stroke:{edge};}}.edgeLabel text{{fill:{};font-weight:500;}}.edgeLabel rect,.edgeLabelBg{{fill:{};stroke:none;stroke-width:0;}}</style>{body}",
        t.node_fill,
        t.node_border,
        t.text,
        t.edge_label_bg,
        edge = t.edge,
    );
    hoist_edge_labels(&draw_people(&themed, &t.text), &t)
}

pub(super) fn with_mermaid_text_weight(svg: &[u8], bold_small_text: bool) -> Option<Vec<u8>> {
    let (from, to) = if bold_small_text {
        ("500", "600")
    } else {
        ("600", "500")
    };
    let text = std::str::from_utf8(svg).ok()?;
    let weighted = text
        .replace(
            &format!("font-weight=\"{from}\""),
            &format!("font-weight=\"{to}\""),
        )
        .replace(
            &format!("font-weight:{from};"),
            &format!("font-weight:{to};"),
        );
    (weighted != text).then(|| weighted.into_bytes())
}
