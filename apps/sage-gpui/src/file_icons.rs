//! The icon of a file, by its extension: the file trees, tabs, Quick Open and the edits of a chat.

use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement as _, ParentElement as _, Styled as _, div, px, rgb,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::tinted_icon;

pub fn render_file_icon(path: &str, size_px: f32, palette: &SagePalette) -> AnyElement {
    let pick = |dark, light| Hsla::from(rgb(if palette.is_dark { dark } else { light }));
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let badge = |text: &'static str, size: f32, color| {
        let letters = div().text_size(px(size)).font_weight(FontWeight::BOLD);
        letters.text_color(color).child(text).into_any_element()
    };
    let icon = |icon: Icon, color| tinted_icon(icon, size_px, color).into_any_element();
    let file = |color| icon(IconName::File.into(), color);
    let mark = match extension.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdx" => {
            badge("M↓", (size_px - 3.5).max(9.0), pick(0x4ade80, 0x15803d))
        }
        "sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd" => {
            let sign = badge("$", (size_px - 1.5).max(10.0), pick(0x34d399, 0x047857));
            let sign = div().font_family(MONO_FONT_FAMILY).child(sign);
            sign.into_any_element()
        }
        "rs" => file(pick(0xfb923c, 0xc2410c)),
        "ts" | "tsx" | "mts" | "cts" => file(pick(0x60a5fa, 0x2563eb)),
        "js" | "jsx" | "mjs" | "cjs" => file(pick(0xfacc15, 0xa16207)),
        "py" | "pyi" => file(pick(0x38bdf8, 0x0284c7)),
        "go" => file(pick(0x22d3ee, 0x0891b2)),
        "json" | "jsonc" => icon(IconName::FileText.into(), pick(0xfbbf24, 0xb45309)),
        "txt" | "log" => icon(IconName::FileText.into(), palette.text_muted),
        "toml" | "yaml" | "yml" | "ini" => {
            icon(IconName::Settings2.into(), pick(0xc084fc, 0x7c3aed))
        }
        "html" | "htm" | "xml" => icon(IconName::Globe.into(), pick(0xf97316, 0xea580c)),
        "css" | "scss" | "sass" | "less" => {
            icon(IconName::Palette.into(), pick(0x818cf8, 0x4f46e5))
        }
        "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" => {
            icon(AssetIcon::Images.into(), pick(0xe879f9, 0xa21caf))
        }
        "lock" => icon(AssetIcon::Lock.into(), palette.text_dim),
        _ => file(palette.text_muted),
    };
    h_flex()
        .w(px((size_px + 2.0).max(15.0)))
        .h(px(size_px))
        .flex_shrink_0()
        .justify_center()
        .child(mark)
        .into_any_element()
}
