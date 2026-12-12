//! Exact Sage Dark & Light design tokens, bundled `Google Sans Flex` font,
//! embedded harness/chrome SVGs, and `gpui-component` theme synchronization.

use std::borrow::Cow;

use gpui::{App, Hsla, SharedString, Styled as _, Svg, Window, hsla, px, rgb, svg};
use gpui_component::{Theme, ThemeMode};
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::UiTheme;

/// Bundled variable-weight Google Sans Flex (`wght` 1..1000, OFL-1.1).
pub const UI_FONT_FAMILY: &str = "Google Sans Flex";
#[cfg(windows)]
pub const MONO_FONT_FAMILY: &str = "Cascadia Code";
#[cfg(not(windows))]
pub const MONO_FONT_FAMILY: &str = "JetBrains Mono";

const GOOGLE_SANS_FLEX_TTF: &[u8] =
    include_bytes!("../assets/fonts/google-sans-flex/google-sans-flex-latin.ttf");

/// Raw TTF bytes for the bundled `Google Sans Flex` UI font.
pub fn bundled_ui_font_bytes() -> &'static [u8] {
    GOOGLE_SANS_FLEX_TTF
}

/// Registers bundled UI fonts (`Google Sans Flex`) with GPUI's text system.
pub fn register_bundled_fonts(cx: &App) -> bool {
    cx.text_system()
        .add_fonts(vec![Cow::Borrowed(GOOGLE_SANS_FLEX_TTF)])
        .is_ok()
}

/// Semantic palette extracted verbatim from `global.css` (Dark and Light).
#[derive(Debug, Clone, Copy)]
pub struct SagePalette {
    pub is_dark: bool,
    pub window: Hsla,
    pub card: Hsla,
    pub subcard: Hsla,
    pub composer: Hsla,
    pub composer_frame: Hsla,
    pub raised: Hsla,
    pub popover: Hsla,
    pub submenu: Hsla,
    pub row_selected: Hsla,
    pub row_hover: Hsla,
    pub fill_soft: Hsla,
    pub fill_active: Hsla,
    pub seg_active: Hsla,
    pub card_edge: Hsla,
    pub hairline: Hsla,
    pub hairline_strong: Hsla,
    pub text_primary: Hsla,
    pub text_body: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_placeholder: Hsla,
    pub text_dim: Hsla,
    pub text_disabled: Hsla,
    pub text_inverse: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_muted: Hsla,
    pub accent_surface: Hsla,
    pub accent_text: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_surface: Hsla,
    pub brand_claude: Hsla,
    pub brand_codex: Hsla,
    pub brand_antigravity: Hsla,
    pub brand_pi: Hsla,
    pub diff_add: Hsla,
    pub diff_delete: Hsla,
    pub diff_add_bg: Hsla,
    pub diff_del_bg: Hsla,
}

impl SagePalette {
    pub fn dark() -> Self {
        Self {
            is_dark: true,
            window: rgb(0x111114).into(),
            card: rgb(0x070708).into(),
            subcard: rgb(0x111114).into(),
            composer: rgb(0x15151a).into(),
            composer_frame: rgb(0x0d0d11).into(),
            raised: rgb(0x131317).into(),
            popover: rgb(0x131317).into(),
            submenu: rgb(0x1a1a1f).into(),
            row_selected: rgb(0x1f1f24).into(),
            row_hover: hsla(0.0, 0.0, 1.0, 0.042),
            fill_soft: hsla(0.0, 0.0, 1.0, 0.075),
            fill_active: hsla(0.0, 0.0, 1.0, 0.09),
            seg_active: hsla(0.0, 0.0, 1.0, 0.12),
            card_edge: hsla(0.0, 0.0, 1.0, 0.10),
            hairline: hsla(0.0, 0.0, 1.0, 0.06),
            hairline_strong: hsla(0.0, 0.0, 1.0, 0.08),
            text_primary: rgb(0xffffff).into(),
            text_body: rgb(0xe4e5ec).into(),
            text_secondary: rgb(0xbcbdc6).into(),
            text_muted: rgb(0x87888f).into(),
            text_placeholder: rgb(0x80818a).into(),
            text_dim: rgb(0x636470).into(),
            text_disabled: rgb(0x636470).into(),
            text_inverse: rgb(0x07111c).into(),
            accent: rgb(0x4c9df3).into(),
            accent_hover: rgb(0x75b4f7).into(),
            accent_muted: rgb(0x2a4b6d).into(),
            accent_surface: hsla(211.0 / 360.0, 0.87, 0.63, 0.14),
            accent_text: rgb(0xa6cff9).into(),
            success: rgb(0x7aae66).into(),
            warning: rgb(0xf3c949).into(),
            danger: rgb(0xde5555).into(),
            danger_surface: rgb(0x280b0a).into(),
            brand_claude: rgb(0xeb8a60).into(),
            brand_codex: rgb(0x75b4f7).into(),
            brand_antigravity: rgb(0xa78bfa).into(),
            brand_pi: rgb(0xbcbdc6).into(),
            diff_add: rgb(0x68d983).into(),
            diff_delete: rgb(0xef6d67).into(),
            diff_add_bg: hsla(103.0 / 360.0, 0.31, 0.54, 0.13),
            diff_del_bg: hsla(3.0 / 360.0, 0.81, 0.67, 0.13),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            window: rgb(0xf4f4f6).into(),
            card: rgb(0xffffff).into(),
            subcard: rgb(0xf7f7f9).into(),
            composer: rgb(0xffffff).into(),
            composer_frame: rgb(0xecedf0).into(),
            raised: rgb(0xffffff).into(),
            popover: rgb(0xffffff).into(),
            submenu: rgb(0xf4f4f6).into(),
            row_selected: rgb(0xe6e8ee).into(),
            row_hover: hsla(240.0 / 360.0, 0.10, 0.08, 0.045),
            fill_soft: hsla(240.0 / 360.0, 0.10, 0.08, 0.08),
            fill_active: hsla(240.0 / 360.0, 0.10, 0.08, 0.11),
            seg_active: rgb(0xffffff).into(),
            card_edge: hsla(240.0 / 360.0, 0.10, 0.08, 0.10),
            hairline: hsla(240.0 / 360.0, 0.10, 0.08, 0.08),
            hairline_strong: hsla(240.0 / 360.0, 0.10, 0.08, 0.14),
            text_primary: rgb(0x111114).into(),
            text_body: rgb(0x22242a).into(),
            text_secondary: rgb(0x3f424a).into(),
            text_muted: rgb(0x5c606a).into(),
            text_placeholder: rgb(0x666a75).into(),
            text_dim: rgb(0x8e939e).into(),
            text_disabled: rgb(0xa1a5af).into(),
            text_inverse: rgb(0xffffff).into(),
            accent: rgb(0x2563eb).into(),
            accent_hover: rgb(0x1d4ed8).into(),
            accent_muted: rgb(0xbfdbfe).into(),
            accent_surface: rgb(0xdbeafe).into(),
            accent_text: rgb(0x1d4ed8).into(),
            success: rgb(0x256d34).into(),
            warning: rgb(0x855900).into(),
            danger: rgb(0xb82e2b).into(),
            danger_surface: rgb(0xfdf1f0).into(),
            brand_claude: rgb(0xc25124).into(),
            brand_codex: rgb(0x1d5fb8).into(),
            brand_antigravity: rgb(0x6441c4).into(),
            brand_pi: rgb(0x256d34).into(),
            diff_add: rgb(0x1e7e34).into(),
            diff_delete: rgb(0xc62828).into(),
            diff_add_bg: hsla(133.0 / 360.0, 0.49, 0.35, 0.12),
            diff_del_bg: hsla(1.0 / 360.0, 0.62, 0.45, 0.12),
        }
    }

    pub fn for_ui_theme(theme: UiTheme) -> Self {
        match theme {
            UiTheme::Light => Self::light(),
            UiTheme::Dark | UiTheme::System => Self::dark(),
        }
    }
}

/// Synchronizes `gpui_component::Theme` colors, fonts, and radii with Sage's active palette.
pub fn apply_sage_theme(theme: UiTheme, window: Option<&mut Window>, cx: &mut App) {
    let palette = SagePalette::for_ui_theme(theme);
    let mode = if palette.is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, window, cx);
    let global = Theme::global_mut(cx);
    global.font_family = UI_FONT_FAMILY.into();
    global.mono_font_family = MONO_FONT_FAMILY.into();
    global.font_size = px(14.0);
    global.mono_font_size = px(13.0);
    global.radius = px(10.0);
    global.radius_lg = px(12.0);
    global.colors.background = palette.card;
    global.colors.foreground = palette.text_primary;
    global.colors.muted = palette.subcard;
    global.colors.muted_foreground = palette.text_muted;
    global.colors.border = palette.hairline;
    global.colors.input = palette.hairline_strong;
    global.colors.accent = palette.row_hover;
    global.colors.accent_foreground = palette.text_primary;
    global.colors.primary = palette.accent;
    global.colors.primary_hover = palette.accent_hover;
    global.colors.primary_foreground = palette.text_inverse;
    global.colors.button_primary = palette.accent;
    global.colors.button_primary_hover = palette.accent_hover;
    global.colors.button_primary_active = palette.accent_muted;
    global.colors.button_primary_foreground = palette.text_inverse;
    global.colors.secondary = palette.subcard;
    global.colors.secondary_hover = palette.row_selected;
    global.colors.secondary_foreground = palette.text_primary;
    global.colors.sidebar = palette.window;
    global.colors.sidebar_border = palette.hairline;
    global.colors.sidebar_accent = palette.row_selected;
    global.colors.sidebar_accent_foreground = palette.text_primary;
    global.colors.title_bar = palette.window;
    global.colors.title_bar_border = palette.hairline;
    global.colors.popover = palette.popover;
    global.colors.popover_foreground = palette.text_primary;
    global.colors.list = palette.card;
    global.colors.list_active = palette.row_selected;
    global.colors.list_hover = palette.row_hover;
    global.colors.tab_bar = palette.window;
    global.colors.tab_active = palette.card;
    global.colors.tab_active_foreground = palette.text_primary;
    global.colors.tab_foreground = palette.text_muted;
    global.colors.danger = palette.danger;
    global.colors.success = palette.success;
    global.colors.warning = palette.warning;
    global.colors.link = palette.accent_text;
    global.colors.link_hover = palette.accent_hover;
}

const EMBEDDED_SVG_ASSETS: [(&str, &[u8]); 12] = [
    (
        "harnesses/claude.svg",
        include_bytes!("../assets/harnesses/harness-claude.svg"),
    ),
    (
        "harnesses/codex.svg",
        include_bytes!("../assets/harnesses/harness-codex.svg"),
    ),
    (
        "harnesses/antigravity.svg",
        include_bytes!("../assets/harnesses/harness-antigravity.svg"),
    ),
    (
        "harnesses/pi.svg",
        include_bytes!("../assets/harnesses/harness-pi.svg"),
    ),
    (
        "harnesses/opencode.svg",
        include_bytes!("../assets/harnesses/harness-opencode.svg"),
    ),
    (
        "harnesses/generic.svg",
        include_bytes!("../assets/harnesses/harness-generic.svg"),
    ),
    (
        "harnesses/sage-mark.svg",
        include_bytes!("../assets/harnesses/sage-mark.svg"),
    ),
    (
        "chrome/chat-resources.svg",
        include_bytes!("../assets/chrome/chat-resources.svg"),
    ),
    (
        "chrome/history.svg",
        include_bytes!("../assets/chrome/history.svg"),
    ),
    (
        "chrome/panel-right-close.svg",
        include_bytes!("../assets/chrome/panel-right-close.svg"),
    ),
    (
        "chrome/panel-right-open-filled.svg",
        include_bytes!("../assets/chrome/panel-right-open-filled.svg"),
    ),
    (
        "chrome/panel-bottom.svg",
        include_bytes!("../assets/chrome/panel-bottom.svg"),
    ),
];

/// Resolves embedded Sage SVG asset bytes (harnesses + chrome) for GPUI's `AssetSource`.
pub fn load_embedded_harness_svg(path: &str) -> Option<Cow<'static, [u8]>> {
    EMBEDDED_SVG_ASSETS
        .iter()
        .find(|(asset_path, _)| *asset_path == path)
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
}

/// Lists all embedded Sage SVG asset paths under `prefix`.
pub fn list_embedded_harness_svgs(prefix: &str) -> Vec<SharedString> {
    EMBEDDED_SVG_ASSETS
        .iter()
        .filter(|(asset_path, _)| asset_path.starts_with(prefix))
        .map(|(asset_path, _)| SharedString::from(*asset_path))
        .collect()
}

/// Canonical asset path for a harness brand mark.
pub fn harness_brand_svg_path(brand: Option<HarnessBrand>) -> &'static str {
    match brand {
        Some(HarnessBrand::Claude) => "harnesses/claude.svg",
        Some(HarnessBrand::Codex) => "harnesses/codex.svg",
        Some(HarnessBrand::Antigravity) => "harnesses/antigravity.svg",
        Some(HarnessBrand::Pi) => "harnesses/pi.svg",
        Some(HarnessBrand::OpenCode) => "harnesses/opencode.svg",
        None => "harnesses/generic.svg",
    }
}

/// Renders a crisp brand-colored harness SVG icon at `size_px`.
pub fn harness_brand_icon(brand: Option<HarnessBrand>, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(harness_brand_svg_path(brand))
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}

/// Renders the Sage brand mark SVG at `size_px`.
pub fn sage_mark_icon(size_px: f32, color: Hsla) -> Svg {
    svg()
        .path("harnesses/sage-mark.svg")
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}
