//! Finalized Sage Linear Calm Warm Dark (default), Original Cool Dark, and Light
//! design tokens, bundled `Google Sans Flex` font, and `gpui-component` theme sync.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Hsla, Window, WindowAppearance, hsla, px, rgb};
use gpui_component::{Theme, ThemeMode};
use sage_workbench_store::UiTheme;

static SYSTEM_LIGHT_THEME: AtomicBool = AtomicBool::new(false);

/// Updates cached OS light/dark appearance so `UiTheme::System` follows the host window.
pub fn sync_system_appearance(window: &Window) {
    let is_light = matches!(
        window.appearance(),
        WindowAppearance::Light | WindowAppearance::VibrantLight
    );
    SYSTEM_LIGHT_THEME.store(is_light, Ordering::Relaxed);
}

#[path = "theme_presets.rs"]
pub mod presets;

pub use self::presets::{
    ACCENT_SWATCHES, AccentSwatch, active_accent_hex, active_ui_density, active_ui_font_size,
    apply_accent_hex, apply_accent_rgb, density_px, format_rgb_hex, parse_hex_rgb,
    reset_appearance_tokens, swatch_for_hex, sync_appearance_tokens,
};
pub use crate::theme_icons::{
    antigravity_logo_image, context_ring_fill_svg_path, context_ring_track_svg_path,
    harness_brand_icon, harness_brand_svg_path, list_embedded_harness_svgs,
    load_embedded_harness_svg, sage_mark_icon, split_ring_bot_svg_path, split_ring_top_svg_path,
    split_ring_track_svg_path,
};

/// Bundled variable-weight Google Sans Flex (`wght` 1..1000, OFL-1.1).
pub const UI_FONT_FAMILY: &str = "Google Sans Flex";
#[cfg(windows)]
pub const MONO_FONT_FAMILY: &str = "Cascadia Code";
#[cfg(not(windows))]
pub const MONO_FONT_FAMILY: &str = "JetBrains Mono";

const GOOGLE_SANS_FLEX_TTF: &[u8] =
    include_bytes!("../assets/fonts/google-sans-flex/google-sans-flex-latin.ttf");

/// Dark palette preset selectable in Settings and TitleBar/Command Palette.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DarkThemePreset {
    /// Finalized Linear Calm + Warm Charcoal (`#151514` shell / `#1B1B1A` pane / `#222220` input).
    #[default]
    Warm,
    /// Original Cool Dark (`#111114` shell / `#070708` pane / `#15151A` input).
    Original,
}

impl DarkThemePreset {
    pub fn from_preset_str(preset: &str) -> Self {
        if preset.eq_ignore_ascii_case("original") {
            Self::Original
        } else {
            Self::Warm
        }
    }

    pub const fn as_preset_str(self) -> &'static str {
        match self {
            Self::Warm => "warm",
            Self::Original => "original",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Warm => "Warm Dark (Linear Calm)",
            Self::Original => "Original Dark",
        }
    }
}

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

/// Semantic palette matching our finalized Linear Calm Warm Dark, Original Dark, and Light themes.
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
    /// Default dark theme: finalized Linear Calm + Warm Charcoal.
    pub fn dark() -> Self {
        Self::warm_dark()
    }

    pub fn warm_dark() -> Self {
        Self {
            is_dark: true,
            window: rgb(0x151514).into(),
            card: rgb(0x1b1b1a).into(),
            subcard: rgb(0x181817).into(),
            composer: rgb(0x222220).into(),
            composer_frame: rgb(0x1b1b1a).into(),
            raised: rgb(0x20201e).into(),
            popover: rgb(0x20201e).into(),
            submenu: rgb(0x262624).into(),
            row_selected: rgb(0x2e2e2c).into(),
            row_hover: rgb(0x262624).into(),
            fill_soft: hsla(0.0, 0.0, 1.0, 0.068),
            fill_active: hsla(0.0, 0.0, 1.0, 0.095),
            seg_active: rgb(0x2e2e2c).into(),
            card_edge: rgb(0x272725).into(),
            hairline: rgb(0x272725).into(),
            hairline_strong: rgb(0x363633).into(),
            text_primary: rgb(0xf4f3ef).into(),
            text_body: rgb(0xdcdbd6).into(),
            text_secondary: rgb(0xbcbab2).into(),
            text_muted: rgb(0x9b9a94).into(),
            text_placeholder: rgb(0x8c8b85).into(),
            text_dim: rgb(0x8b8a84).into(),
            text_disabled: rgb(0x6e6d68).into(),
            text_inverse: rgb(0x141413).into(),
            accent: rgb(0x3898ec).into(),
            accent_hover: rgb(0x5aaef6).into(),
            accent_muted: rgb(0x244663).into(),
            accent_surface: hsla(208.0 / 360.0, 0.82, 0.57, 0.14),
            accent_text: rgb(0x8bc5f7).into(),
            success: rgb(0x7aae66).into(),
            warning: rgb(0xf59e0b).into(),
            danger: rgb(0xde5555).into(),
            danger_surface: rgb(0x2c1515).into(),
            brand_claude: rgb(0xeb8a60).into(),
            brand_codex: rgb(0xf4f3ef).into(),
            brand_antigravity: rgb(0xa78bfa).into(),
            brand_pi: rgb(0xd4d4dc).into(),
            diff_add: rgb(0x68d983).into(),
            diff_delete: rgb(0xef6d67).into(),
            diff_add_bg: hsla(133.0 / 360.0, 0.40, 0.46, 0.14),
            diff_del_bg: hsla(3.0 / 360.0, 0.78, 0.60, 0.14),
        }
    }

    pub fn original_dark() -> Self {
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
            row_hover: hsla(0.0, 0.0, 1.0, 0.045),
            fill_soft: hsla(0.0, 0.0, 1.0, 0.075),
            fill_active: hsla(0.0, 0.0, 1.0, 0.095),
            seg_active: hsla(0.0, 0.0, 1.0, 0.12),
            card_edge: hsla(0.0, 0.0, 1.0, 0.09),
            hairline: hsla(0.0, 0.0, 1.0, 0.06),
            hairline_strong: hsla(0.0, 0.0, 1.0, 0.10),
            text_primary: rgb(0xffffff).into(),
            text_body: rgb(0xe4e5ec).into(),
            text_secondary: rgb(0xbcbdc6).into(),
            text_muted: rgb(0x87888f).into(),
            text_placeholder: rgb(0x84858f).into(),
            text_dim: rgb(0x83848f).into(),
            text_disabled: rgb(0x6b6c78).into(),
            text_inverse: rgb(0x07111c).into(),
            accent: rgb(0x4c9df3).into(),
            accent_hover: rgb(0x75b4f7).into(),
            accent_muted: rgb(0x2a4b6d).into(),
            accent_surface: hsla(211.0 / 360.0, 0.87, 0.63, 0.14),
            accent_text: rgb(0xa6cff9).into(),
            success: rgb(0x7aae66).into(),
            warning: rgb(0xf59e0b).into(),
            danger: rgb(0xde5555).into(),
            danger_surface: rgb(0x280b0a).into(),
            brand_claude: rgb(0xeb8a60).into(),
            brand_codex: rgb(0xf4f3ef).into(),
            brand_antigravity: rgb(0xa78bfa).into(),
            brand_pi: rgb(0xd4d4dc).into(),
            diff_add: rgb(0x68d983).into(),
            diff_delete: rgb(0xef6d67).into(),
            diff_add_bg: hsla(103.0 / 360.0, 0.31, 0.54, 0.13),
            diff_del_bg: hsla(3.0 / 360.0, 0.81, 0.67, 0.13),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            window: rgb(0xf4f4f5).into(),
            card: rgb(0xffffff).into(),
            subcard: rgb(0xf9f9fa).into(),
            composer: rgb(0xf9f9fa).into(),
            composer_frame: rgb(0xecedf0).into(),
            raised: rgb(0xffffff).into(),
            popover: rgb(0xffffff).into(),
            submenu: rgb(0xf4f4f5).into(),
            row_selected: rgb(0xe5e5e8).into(),
            row_hover: rgb(0xeeeef0).into(),
            fill_soft: hsla(240.0 / 360.0, 0.08, 0.12, 0.07),
            fill_active: hsla(240.0 / 360.0, 0.08, 0.12, 0.11),
            seg_active: rgb(0xffffff).into(),
            card_edge: rgb(0xe6e6ea).into(),
            hairline: rgb(0xe6e6ea).into(),
            hairline_strong: rgb(0xd4d4da).into(),
            text_primary: rgb(0x111114).into(),
            text_body: rgb(0x27272a).into(),
            text_secondary: rgb(0x3f3f46).into(),
            text_muted: rgb(0x52525b).into(),
            text_placeholder: rgb(0x686870).into(),
            text_dim: rgb(0x6c6c75).into(),
            text_disabled: rgb(0x8a8a94).into(),
            text_inverse: rgb(0xffffff).into(),
            accent: rgb(0x2563eb).into(),
            accent_hover: rgb(0x1d4ed8).into(),
            accent_muted: rgb(0xbfdbfe).into(),
            accent_surface: rgb(0xdbeafe).into(),
            accent_text: rgb(0x1d4ed8).into(),
            success: rgb(0x256d34).into(),
            warning: rgb(0xb45309).into(),
            danger: rgb(0xb82e2b).into(),
            danger_surface: rgb(0xfdf1f0).into(),
            brand_claude: rgb(0xc25124).into(),
            brand_codex: rgb(0x18181b).into(),
            brand_antigravity: rgb(0x6441c4).into(),
            brand_pi: rgb(0x256d34).into(),
            diff_add: rgb(0x1e7e34).into(),
            diff_delete: rgb(0xc62828).into(),
            diff_add_bg: hsla(133.0 / 360.0, 0.49, 0.35, 0.12),
            diff_del_bg: hsla(1.0 / 360.0, 0.62, 0.45, 0.12),
        }
    }

    pub fn for_ui_theme(theme: UiTheme) -> Self {
        Self::for_theme_and_preset(theme, DarkThemePreset::Warm)
    }

    pub fn for_theme_and_preset(theme: UiTheme, preset: DarkThemePreset) -> Self {
        let mut palette = match theme {
            UiTheme::Light => Self::light(),
            UiTheme::System if SYSTEM_LIGHT_THEME.load(Ordering::Relaxed) => Self::light(),
            UiTheme::Dark | UiTheme::System => match preset {
                DarkThemePreset::Warm => Self::warm_dark(),
                DarkThemePreset::Original => Self::original_dark(),
            },
        };
        presets::apply_active_accent(&mut palette);
        palette
    }
}

/// Synchronizes `gpui_component::Theme` colors, fonts, and radii with Sage's active palette.
pub fn apply_sage_theme(theme: UiTheme, window: Option<&mut Window>, cx: &mut App) {
    apply_sage_theme_preset(theme, DarkThemePreset::Warm, window, cx);
}

pub fn apply_sage_theme_preset(
    theme: UiTheme,
    preset: DarkThemePreset,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if let Some(win) = window.as_deref() {
        sync_system_appearance(win);
    }
    let palette = SagePalette::for_theme_and_preset(theme, preset);
    let mode = if palette.is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, window, cx);
    let global = Theme::global_mut(cx);
    global.font_family = UI_FONT_FAMILY.into();
    global.mono_font_family = MONO_FONT_FAMILY.into();
    let ui_font = f32::from(active_ui_font_size());
    global.font_size = px(ui_font);
    global.mono_font_size = px((ui_font - 1.0).max(11.0));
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
