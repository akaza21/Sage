//! Sage Linear Charcoal (default), Obsidian Dark, and Light design tokens,
//! bundled `Google Sans Flex` font, and `gpui-component` theme sync.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Hsla, Window, WindowAppearance, hsla, rgb};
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
    ACCENT_SWATCHES, AccentSwatch, DEFAULT_UI_FONT_SIZE, active_conversation_width,
    active_dark_preset, active_diagram_theme_fingerprint, active_ui_density, active_ui_font_size,
    active_ui_zoom_factor, active_ui_zoom_pct, apply_accent_rgb, color_removed_diff_lines,
    density_px, format_rgb_hex, parse_hex_rgb, shows_context_usage, sync_active_line_highlight,
    sync_appearance_tokens, ui_px,
};
pub use crate::theme_icons::{
    antigravity_logo_image, context_ring_fill_svg_path, context_ring_track_svg_path,
    harness_brand_icon, list_embedded_assets, load_embedded_asset, monogram_tile_colors, sage_icon,
    split_ring_bot_svg_path, split_ring_top_svg_path, split_ring_track_svg_path,
};

/// Canonical harness mark renderer (`CROSS-HARNESS-MCP-SPEC` §3.3 R0): renders official brand
/// logos (preserving full-color Antigravity PNG) or an AA-contrast monogram tile for custom
/// bindings — never a robot glyph.
pub fn harness_mark(
    mark: &sage_ui_model::HarnessMark,
    size_px: f32,
    palette: &SagePalette,
) -> gpui::AnyElement {
    use sage_domain::harness::HarnessBrand;
    let color = match *mark {
        sage_ui_model::HarnessMark::Brand(HarnessBrand::Claude) => palette.brand_claude,
        sage_ui_model::HarnessMark::Brand(HarnessBrand::Codex) => palette.brand_codex,
        sage_ui_model::HarnessMark::Brand(HarnessBrand::Pi) => palette.brand_pi,
        sage_ui_model::HarnessMark::Brand(HarnessBrand::OpenCode) => palette.accent,
        sage_ui_model::HarnessMark::Brand(HarnessBrand::Antigravity) => palette.brand_antigravity,
        sage_ui_model::HarnessMark::Monogram { .. } => palette.text_muted,
    };
    crate::theme_icons::render_harness_mark(mark, size_px, color, palette.is_dark)
}

pub fn harness_icon(
    harness: &sage_domain::harness::HarnessDefinition,
    size_px: f32,
    palette: &SagePalette,
) -> gpui::AnyElement {
    let binding = harness.binding_id.as_ref().unwrap_or(&harness.id);
    let mark =
        sage_ui_model::HarnessMark::from_harness(harness.brand, &harness.name, Some(binding));
    harness_mark(&mark, size_px, palette)
}

/// Like `harness_mark`, preserving a caller-chosen monochrome tint for curated SVG marks while
/// still deriving monogram polarity strictly from `palette.is_dark` (`M1`).
pub fn harness_mark_tinted(
    mark: &sage_ui_model::HarnessMark,
    size_px: f32,
    tint: gpui::Hsla,
    palette: &SagePalette,
) -> gpui::AnyElement {
    crate::theme_icons::render_harness_mark(mark, size_px, tint, palette.is_dark)
}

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
    /// Linear Charcoal (default): `#09090A` shell / `#121213` canvas / `#1A1A1B` elevated / `#4B8CE6` blue.
    #[default]
    Warm,
    /// Obsidian Dark (`#0C0C0E` shell / `#070708` canvas / `#141418` elevated).
    Original,
}

impl DarkThemePreset {
    /// Alias for the default Linear Charcoal preset.
    pub const CHARCOAL: Self = Self::Warm;

    pub fn from_preset_str(preset: &str) -> Self {
        if preset.eq_ignore_ascii_case("original") || preset.eq_ignore_ascii_case("obsidian") {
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
            Self::Warm => "Linear Charcoal",
            Self::Original => "Obsidian Dark",
        }
    }
}

/// Registers bundled UI fonts (`Google Sans Flex`) with GPUI's text system.
pub fn register_bundled_fonts(cx: &App) -> bool {
    cx.text_system()
        .add_fonts(vec![Cow::Borrowed(GOOGLE_SANS_FLEX_TTF)])
        .is_ok()
}

const PROJECT_MARKS_ON_DARK: [u32; 6] =
    [0x91b6e9, 0x92c7ba, 0xc2ace8, 0xe0b48f, 0xe3a3b8, 0xc3c587];
const PROJECT_MARKS_ON_LIGHT: [u32; 6] =
    [0x28548f, 0x1f6152, 0x5f4496, 0x774819, 0x8a3553, 0x545717];

/// Semantic palette for Sage Linear Charcoal, Obsidian Dark, and Light themes.
#[derive(Debug, Clone, Copy)]
pub struct SagePalette {
    pub is_dark: bool,
    pub window: Hsla,
    pub card: Hsla,
    pub surface_elevated: Hsla,
    pub subcard: Hsla,
    pub composer: Hsla,
    pub composer_frame: Hsla,
    pub input_bg: Hsla,
    pub raised: Hsla,
    pub popover: Hsla,
    pub submenu: Hsla,
    pub row_selected: Hsla,
    pub row_hover: Hsla,
    pub notch: Hsla,
    pub row_pressed: Hsla,
    pub selection_bg: Hsla,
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
    pub pr_merged: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_surface: Hsla,
    pub brand_claude: Hsla,
    pub brand_codex: Hsla,
    pub brand_antigravity: Hsla,
    pub brand_pi: Hsla,
    pub project_marks: [Hsla; 6],
    pub diff_add: Hsla,
    pub diff_delete: Hsla,
    pub diff_add_bg: Hsla,
    pub diff_del_bg: Hsla,
}

fn alpha_rgb(hex: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(hex).into();
    color.a = alpha;
    color
}

impl SagePalette {
    pub fn well(&self) -> Hsla {
        if self.is_dark { self.card } else { self.window }
    }

    /// What a dialog puts over everything behind it.
    pub fn dialog_shade(&self) -> Hsla {
        gpui::black().opacity(if self.is_dark { 0.80 } else { 0.50 })
    }

    pub fn on_accent(&self) -> Hsla {
        gpui::white()
    }

    pub fn media_stage_dark(&self) -> Hsla {
        rgb(0x141414).into()
    }

    pub fn media_stage_light(&self) -> Hsla {
        rgb(0xf6f7fa).into()
    }

    pub fn checker_tiles(&self) -> (Hsla, Hsla) {
        if self.is_dark {
            (rgb(0x212121).into(), rgb(0x2e2e2e).into())
        } else {
            (rgb(0xeeeff3).into(), rgb(0xdadce4).into())
        }
    }

    /// Default dark theme: crisp neutral Linear Charcoal.
    pub fn dark() -> Self {
        Self::linear_charcoal()
    }

    /// Exact Linear Charcoal neutral palette (`#09090A` / `#121213` / `#1A1A1B` / `#232325`) with
    /// the canonical Blue accent (`#4B8CE6`); green stays reserved for Git additions / pass.
    pub fn linear_charcoal() -> Self {
        Self {
            is_dark: true,
            window: rgb(0x09090a).into(),
            card: rgb(0x121213).into(),
            surface_elevated: rgb(0x1a1a1b).into(),
            subcard: rgb(0x1a1a1b).into(),
            composer: rgb(0x1a1a1b).into(),
            composer_frame: rgb(0x121213).into(),
            input_bg: rgb(0x161617).into(),
            raised: rgb(0x1a1a1b).into(),
            popover: rgb(0x1a1a1b).into(),
            submenu: rgb(0x1f1f21).into(),
            row_selected: rgb(0x232325).into(),
            row_hover: rgb(0x1c1c1e).into(),
            notch: gpui::black(),
            row_pressed: rgb(0x2a2a2d).into(),
            selection_bg: hsla(214.0 / 360.0, 0.72, 0.56, 0.34),
            fill_soft: hsla(240.0 / 360.0, 0.04, 1.0, 0.055),
            fill_active: hsla(240.0 / 360.0, 0.04, 1.0, 0.09),
            seg_active: rgb(0x2f2f32).into(),
            card_edge: rgb(0x222223).into(),
            hairline: rgb(0x222223).into(),
            hairline_strong: rgb(0x2f2f32).into(),
            text_primary: rgb(0xececed).into(),
            text_body: rgb(0xdcdce0).into(),
            text_secondary: rgb(0xa1a1a6).into(),
            text_muted: rgb(0x84848a).into(),
            text_placeholder: rgb(0x828288).into(),
            text_dim: rgb(0x6e6e73).into(),
            text_disabled: rgb(0x525258).into(),
            text_inverse: rgb(0x141413).into(),
            accent: rgb(0x4b8ce6).into(),
            accent_hover: rgb(0x6fa3eb).into(),
            accent_muted: rgb(0x2b4468).into(),
            accent_surface: alpha_rgb(0x4b8ce6, 0.14),
            accent_text: rgb(0xa0c0ed).into(),
            success: rgb(0x6bb87b).into(),
            pr_merged: rgb(0xa78bfa).into(),
            warning: rgb(0xe5a43b).into(),
            danger: rgb(0xe05d5d).into(),
            danger_surface: rgb(0x2a1416).into(),
            brand_claude: rgb(0xeb8a60).into(),
            brand_codex: rgb(0xececed).into(),
            brand_antigravity: rgb(0xa78bfa).into(),
            brand_pi: rgb(0xd4d4dc).into(),
            project_marks: PROJECT_MARKS_ON_DARK.map(|hex| rgb(hex).into()),
            diff_add: rgb(0x68d983).into(),
            diff_delete: rgb(0xef6d67).into(),
            diff_add_bg: hsla(133.0 / 360.0, 0.40, 0.46, 0.14),
            diff_del_bg: hsla(3.0 / 360.0, 0.78, 0.60, 0.14),
        }
    }

    pub fn original_dark() -> Self {
        Self {
            is_dark: true,
            window: rgb(0x0c0c0e).into(),
            card: rgb(0x070708).into(),
            surface_elevated: rgb(0x131317).into(),
            subcard: rgb(0x131317).into(),
            composer: rgb(0x15151a).into(),
            composer_frame: rgb(0x0d0d11).into(),
            input_bg: rgb(0x0f0f13).into(),
            raised: rgb(0x131317).into(),
            popover: rgb(0x131317).into(),
            submenu: rgb(0x1a1a1f).into(),
            row_selected: rgb(0x1f1f24).into(),
            row_hover: rgb(0x17171c).into(),
            notch: gpui::black(),
            row_pressed: rgb(0x27272e).into(),
            selection_bg: hsla(214.0 / 360.0, 0.72, 0.56, 0.34),
            fill_soft: hsla(240.0 / 360.0, 0.04, 1.0, 0.065),
            fill_active: hsla(240.0 / 360.0, 0.04, 1.0, 0.095),
            seg_active: rgb(0x2c2c33).into(),
            card_edge: rgb(0x1f1f24).into(),
            hairline: rgb(0x1c1c21).into(),
            hairline_strong: rgb(0x2c2c33).into(),
            text_primary: rgb(0xf4f4f6).into(),
            text_body: rgb(0xe4e5ec).into(),
            text_secondary: rgb(0xbcbdc6).into(),
            text_muted: rgb(0x87888f).into(),
            text_placeholder: rgb(0x84858f).into(),
            text_dim: rgb(0x6e6f79).into(),
            text_disabled: rgb(0x555661).into(),
            text_inverse: rgb(0x141413).into(),
            accent: rgb(0x4b8ce6).into(),
            accent_hover: rgb(0x6fa3eb).into(),
            accent_muted: rgb(0x2b4468).into(),
            accent_surface: alpha_rgb(0x4b8ce6, 0.14),
            accent_text: rgb(0xa0c0ed).into(),
            success: rgb(0x6bb87b).into(),
            pr_merged: rgb(0xa78bfa).into(),
            warning: rgb(0xe5a43b).into(),
            danger: rgb(0xe05d5d).into(),
            danger_surface: rgb(0x280b0a).into(),
            brand_claude: rgb(0xeb8a60).into(),
            brand_codex: rgb(0xf4f4f6).into(),
            brand_antigravity: rgb(0xa78bfa).into(),
            brand_pi: rgb(0xd4d4dc).into(),
            project_marks: PROJECT_MARKS_ON_DARK.map(|hex| rgb(hex).into()),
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
            surface_elevated: rgb(0xf9f9fa).into(),
            subcard: rgb(0xf9f9fa).into(),
            composer: rgb(0xf9f9fa).into(),
            composer_frame: rgb(0xecedf0).into(),
            input_bg: rgb(0xf4f4f5).into(),
            raised: rgb(0xffffff).into(),
            popover: rgb(0xffffff).into(),
            submenu: rgb(0xf4f4f5).into(),
            row_selected: rgb(0xe5e5e8).into(),
            row_hover: rgb(0xeeeef0).into(),
            notch: gpui::white(),
            row_pressed: rgb(0xdcdce0).into(),
            selection_bg: hsla(214.0 / 360.0, 0.85, 0.60, 0.28),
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
            accent_hover: rgb(0x1451d8).into(),
            accent_muted: rgb(0xc2d0ef).into(),
            accent_surface: rgb(0xe1e8fa).into(),
            accent_text: rgb(0x124ac4).into(),
            success: rgb(0x256d34).into(),
            pr_merged: rgb(0x6441c4).into(),
            warning: rgb(0xb45309).into(),
            danger: rgb(0xb82e2b).into(),
            danger_surface: rgb(0xfdf1f0).into(),
            brand_claude: rgb(0xc25124).into(),
            brand_codex: rgb(0x18181b).into(),
            brand_antigravity: rgb(0x6441c4).into(),
            brand_pi: rgb(0x27272a).into(),
            project_marks: PROJECT_MARKS_ON_LIGHT.map(|hex| rgb(hex).into()),
            diff_add: rgb(0x1e7e34).into(),
            diff_delete: rgb(0xc62828).into(),
            diff_add_bg: hsla(133.0 / 360.0, 0.49, 0.35, 0.12),
            diff_del_bg: hsla(1.0 / 360.0, 0.62, 0.45, 0.12),
        }
    }

    pub fn for_theme_and_preset(theme: UiTheme, preset: DarkThemePreset) -> Self {
        let mut palette = match theme {
            UiTheme::Light => Self::light(),
            UiTheme::System if SYSTEM_LIGHT_THEME.load(Ordering::Relaxed) => Self::light(),
            UiTheme::Dark | UiTheme::System => match preset {
                DarkThemePreset::Warm => Self::linear_charcoal(),
                DarkThemePreset::Original => Self::original_dark(),
            },
        };
        presets::apply_active_accent(&mut palette);
        palette
    }
}

pub fn apply_sage_theme_preset(
    theme: UiTheme,
    preset: DarkThemePreset,
    mut window: Option<&mut Window>,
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
    Theme::change(mode, window.as_deref_mut(), cx);
    presets::apply_gpui_theme_tokens(Theme::global_mut(cx), &palette);
    Theme::sync_base(cx);
    presets::apply_slim_scrollbars(cx);
    if let Some(win) = window {
        win.set_rem_size(Theme::global(cx).font_size);
        win.refresh();
    }
}
