//! Shared file-type icon and color helper (`F4`) used across the right-pane workspace tree,
//! Editor Explorer, Quick Open, file tabs, and chat file-edit summaries.

use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement as _, ParentElement as _, Styled as _, div, px, rgb,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

/// Visual glyph representation for a file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconGlyph {
    MarkdownBadge,
    ShellBadge,
    File,
    FileText,
    Config,
    Web,
    Style,
    Image,
    Lock,
}

/// Resolved file-type icon specification (glyph + theme-aware tint).
#[derive(Debug, Clone, Copy)]
pub struct FileIconSpec {
    pub glyph: FileIconGlyph,
    pub color: Hsla,
    pub label: &'static str,
}

fn extension_of(path: &str) -> &str {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file_name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
}

/// Maps a file path to its shared icon glyph and theme-aware accent color.
pub fn file_icon_spec(path: &str, palette: &SagePalette) -> FileIconSpec {
    let dark = palette.is_dark;
    let pick = |d: u32, l: u32| -> Hsla { rgb(if dark { d } else { l }).into() };
    let ext = extension_of(path).to_ascii_lowercase();

    match ext.as_str() {
        "md" | "markdown" | "mdx" => FileIconSpec {
            glyph: FileIconGlyph::MarkdownBadge,
            color: pick(0x4ade80, 0x15803d),
            label: "markdown",
        },
        "sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd" => FileIconSpec {
            glyph: FileIconGlyph::ShellBadge,
            color: pick(0x34d399, 0x047857),
            label: "shell",
        },
        "rs" => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: pick(0xfb923c, 0xc2410c),
            label: "rust",
        },
        "ts" | "tsx" | "mts" | "cts" => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: pick(0x60a5fa, 0x2563eb),
            label: "typescript",
        },
        "js" | "jsx" | "mjs" | "cjs" => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: pick(0xfacc15, 0xa16207),
            label: "javascript",
        },
        "json" | "jsonc" => FileIconSpec {
            glyph: FileIconGlyph::FileText,
            color: pick(0xfbbf24, 0xb45309),
            label: "json",
        },
        "toml" | "yaml" | "yml" | "ini" => FileIconSpec {
            glyph: FileIconGlyph::Config,
            color: pick(0xc084fc, 0x7c3aed),
            label: "config",
        },
        "py" | "pyi" => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: pick(0x38bdf8, 0x0284c7),
            label: "python",
        },
        "go" => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: pick(0x22d3ee, 0x0891b2),
            label: "go",
        },
        "html" | "htm" | "xml" => FileIconSpec {
            glyph: FileIconGlyph::Web,
            color: pick(0xf97316, 0xea580c),
            label: "html",
        },
        "css" | "scss" | "sass" | "less" => FileIconSpec {
            glyph: FileIconGlyph::Style,
            color: pick(0x818cf8, 0x4f46e5),
            label: "css",
        },
        "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" => FileIconSpec {
            glyph: FileIconGlyph::Image,
            color: pick(0xe879f9, 0xa21caf),
            label: "image",
        },
        "lock" => FileIconSpec {
            glyph: FileIconGlyph::Lock,
            color: palette.text_dim,
            label: "lock",
        },
        "txt" | "log" => FileIconSpec {
            glyph: FileIconGlyph::FileText,
            color: palette.text_muted,
            label: "text",
        },
        _ => FileIconSpec {
            glyph: FileIconGlyph::File,
            color: palette.text_muted,
            label: "file",
        },
    }
}

/// Renders the file-type icon at `size_px` with consistent horizontal alignment.
pub fn render_file_icon(path: &str, size_px: f32, palette: &SagePalette) -> AnyElement {
    let spec = file_icon_spec(path, palette);
    let box_w = (size_px + 2.0).max(15.0);
    let wrap = || {
        div()
            .w(px(box_w))
            .h(px(size_px))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
    };
    match spec.glyph {
        FileIconGlyph::MarkdownBadge => wrap()
            .text_size(px((size_px - 3.5).max(9.0)))
            .font_weight(FontWeight::BOLD)
            .text_color(spec.color)
            .child("M↓")
            .into_any_element(),
        FileIconGlyph::ShellBadge => wrap()
            .font_family(crate::theme::MONO_FONT_FAMILY)
            .text_size(px((size_px - 1.5).max(10.0)))
            .font_weight(FontWeight::BOLD)
            .text_color(spec.color)
            .child("$")
            .into_any_element(),
        FileIconGlyph::File => wrap()
            .child(
                Icon::new(IconName::File)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::FileText => wrap()
            .child(
                Icon::new(IconName::FileText)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::Config => wrap()
            .child(
                Icon::new(IconName::Settings2)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::Web => wrap()
            .child(
                Icon::new(IconName::Globe)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::Style => wrap()
            .child(
                Icon::new(IconName::Palette)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::Image => wrap()
            .child(
                Icon::new(AssetIcon::Images)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
        FileIconGlyph::Lock => wrap()
            .child(
                Icon::new(AssetIcon::Lock)
                    .size(px(size_px))
                    .text_color(spec.color),
            )
            .into_any_element(),
    }
}
