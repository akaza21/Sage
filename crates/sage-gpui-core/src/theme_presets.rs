//! Curated accent color swatches, hex-to-HSLA palette derivation, and live atomic
//! appearance tokens (accent color, UI font size, interface density).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};
use std::time::Duration;

use gpui::{Hsla, Pixels, hsla, px, rgb};
use gpui_base::input::CursorBlink;
use gpui_component::Theme;
use gpui_component::highlighter::LanguageRegistry;
use sage_workbench_store::{
    ConversationWidth, DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT, UiAppearance,
    UiDensity,
};

use super::{MONO_FONT_FAMILY, SagePalette, UI_FONT_FAMILY};

const ACCENT_SET_BIT: u32 = 0x0100_0000;

static ACTIVE_DARK_ACCENT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_LIGHT_ACCENT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_DARK_PRESET_ORIGINAL: AtomicBool = AtomicBool::new(false);
static HIGHLIGHT_ACTIVE_LINE: AtomicBool = AtomicBool::new(true);
pub const DEFAULT_UI_FONT_SIZE: u8 = 14;
static ACTIVE_UI_FONT_SIZE: AtomicU8 = AtomicU8::new(DEFAULT_UI_FONT_SIZE);
static ACTIVE_UI_ZOOM_PCT: AtomicU16 = AtomicU16::new(DEFAULT_UI_ZOOM_PCT);
static ACTIVE_UI_DENSITY: AtomicU8 = AtomicU8::new(1);
static CONVERSATION_WIDTH: AtomicU32 =
    AtomicU32::new(conversation_width_px(ConversationWidth::Default));
static SHOW_CONTEXT_USAGE: AtomicBool = AtomicBool::new(true);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentSwatch {
    pub id: &'static str,
    pub label: &'static str,
    pub dark_hex: &'static str,
    pub light_hex: &'static str,
}

/// Curated Linear / Sage accent color swatches with tuned dark & light hex values. Blue is the
/// canonical default; green (Emerald) is an explicit pick only, since green otherwise means Git
/// additions, diff `+` lines, and pass indicators.
pub const ACCENT_SWATCHES: &[AccentSwatch] = &[
    AccentSwatch {
        id: "blue",
        label: "Blue",
        dark_hex: "#4B8CE6",
        light_hex: "#2563EB",
    },
    AccentSwatch {
        id: "indigo",
        label: "Indigo",
        dark_hex: "#5E6AD2",
        light_hex: "#4F5BD5",
    },
    AccentSwatch {
        id: "emerald",
        label: "Emerald",
        dark_hex: "#34D399",
        light_hex: "#059669",
    },
    AccentSwatch {
        id: "violet",
        label: "Violet",
        dark_hex: "#A78BFA",
        light_hex: "#7C3AED",
    },
    AccentSwatch {
        id: "amber",
        label: "Amber",
        dark_hex: "#F59E0B",
        light_hex: "#D97706",
    },
    AccentSwatch {
        id: "rose",
        label: "Rose",
        dark_hex: "#FB7185",
        light_hex: "#E11D48",
    },
    AccentSwatch {
        id: "neutral",
        label: "Neutral",
        dark_hex: "#A1A1AA",
        light_hex: "#52525B",
    },
];

pub fn parse_hex_rgb(hex: &str) -> Option<u32> {
    let trimmed = hex.trim().strip_prefix('#')?;
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(trimmed, 16).ok()
}

pub fn format_rgb_hex(value: u32) -> String {
    format!("#{:06X}", value & 0x00FF_FFFF)
}

fn is_legacy_default_accent(is_dark: bool, rgb_val: u32) -> bool {
    if is_dark {
        matches!(rgb_val, 0x3898EC | 0x4C9DF3)
    } else {
        rgb_val == 0x2563EB
    }
}

pub fn sync_appearance_tokens(appearance: &UiAppearance) {
    let dark_val = parse_hex_rgb(&appearance.dark_theme.accent)
        .filter(|v| !is_legacy_default_accent(true, *v))
        .map(|v| ACCENT_SET_BIT | v)
        .unwrap_or(0);
    let light_val = parse_hex_rgb(&appearance.light_theme.accent)
        .filter(|v| !is_legacy_default_accent(false, *v))
        .map(|v| ACCENT_SET_BIT | v)
        .unwrap_or(0);
    ACTIVE_DARK_ACCENT.store(dark_val, Ordering::Relaxed);
    ACTIVE_LIGHT_ACCENT.store(light_val, Ordering::Relaxed);
    ACTIVE_DARK_PRESET_ORIGINAL.store(
        matches!(
            super::DarkThemePreset::from_preset_str(&appearance.dark_theme.preset),
            super::DarkThemePreset::Original
        ),
        Ordering::Relaxed,
    );
    ACTIVE_UI_FONT_SIZE.store(appearance.font_size.clamp(12, 18), Ordering::Relaxed);
    ACTIVE_UI_ZOOM_PCT.store(
        appearance.zoom_pct.clamp(MIN_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT),
        Ordering::Relaxed,
    );
    ACTIVE_UI_DENSITY.store(density_to_u8(appearance.density), Ordering::Relaxed);
    CONVERSATION_WIDTH.store(
        conversation_width_px(appearance.conversation_width),
        Ordering::Relaxed,
    );
    SHOW_CONTEXT_USAGE.store(appearance.show_context_usage, Ordering::Relaxed);
}

const fn conversation_width_px(width: ConversationWidth) -> u32 {
    match width {
        ConversationWidth::Narrow => 600,
        ConversationWidth::Default => 728,
        ConversationWidth::Wide => 960,
        ConversationWidth::Fill => 10_000,
    }
}

pub fn active_conversation_width() -> Pixels {
    px(CONVERSATION_WIDTH.load(Ordering::Relaxed) as f32)
}

pub fn shows_context_usage() -> bool {
    SHOW_CONTEXT_USAGE.load(Ordering::Relaxed)
}

pub fn active_dark_preset() -> super::DarkThemePreset {
    if ACTIVE_DARK_PRESET_ORIGINAL.load(Ordering::Relaxed) {
        super::DarkThemePreset::Original
    } else {
        super::DarkThemePreset::Warm
    }
}

/// Returns whether the choice changed, so the theme has to be applied again.
pub fn sync_active_line_highlight(highlight: bool) -> bool {
    HIGHLIGHT_ACTIVE_LINE.swap(highlight, Ordering::Relaxed) != highlight
}

/// Stable fingerprint of the active dark preset + accent color for diagram raster cache keys (`V6`).
pub fn active_diagram_theme_fingerprint(is_dark: bool) -> u32 {
    if is_dark {
        let preset_bit = u32::from(ACTIVE_DARK_PRESET_ORIGINAL.load(Ordering::Relaxed)) << 25;
        preset_bit | ACTIVE_DARK_ACCENT.load(Ordering::Relaxed)
    } else {
        ACTIVE_LIGHT_ACCENT.load(Ordering::Relaxed)
    }
}

pub fn active_ui_font_size() -> u8 {
    ACTIVE_UI_FONT_SIZE.load(Ordering::Relaxed).clamp(12, 18)
}

pub fn active_ui_zoom_pct() -> u16 {
    ACTIVE_UI_ZOOM_PCT
        .load(Ordering::Relaxed)
        .clamp(MIN_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT)
}

pub fn active_ui_zoom_factor() -> f32 {
    f32::from(active_ui_zoom_pct()) / 100.0
}

/// A length that grows with Interface Font Size and Global App Zoom (`size` at 14px / 100%).
pub fn ui_px(size: f32) -> Pixels {
    px(size
        * (f32::from(active_ui_font_size()) / f32::from(DEFAULT_UI_FONT_SIZE))
        * active_ui_zoom_factor())
}

pub fn active_ui_density() -> UiDensity {
    u8_to_density(ACTIVE_UI_DENSITY.load(Ordering::Relaxed))
}

pub(super) fn apply_active_accent(palette: &mut SagePalette) {
    let raw = if palette.is_dark {
        ACTIVE_DARK_ACCENT.load(Ordering::Relaxed)
    } else {
        ACTIVE_LIGHT_ACCENT.load(Ordering::Relaxed)
    };
    if raw & ACCENT_SET_BIT == 0 {
        return;
    }
    let rgb_val = raw & 0x00FF_FFFF;
    if palette.accent == rgb(rgb_val).into() {
        return;
    }
    apply_accent_rgb(palette, rgb_val);
}

pub fn apply_accent_rgb(palette: &mut SagePalette, rgb_val: u32) {
    let accent: Hsla = rgb(rgb_val).into();
    let r = ((rgb_val >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb_val >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb_val & 0xFF) as f32 / 255.0;
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;

    palette.accent = accent;
    if palette.is_dark {
        palette.accent_hover = hsla(accent.h, accent.s, (accent.l + 0.08).min(0.86), 1.0);
        palette.accent_muted = hsla(
            accent.h,
            (accent.s * 0.55).min(0.60),
            (accent.l * 0.48).clamp(0.20, 0.34),
            1.0,
        );
        palette.accent_surface = hsla(accent.h, accent.s, accent.l.clamp(0.45, 0.65), 0.14);
        palette.accent_text = hsla(
            accent.h,
            (accent.s * 0.90).min(0.95),
            (accent.l + 0.18).clamp(0.72, 0.86),
            1.0,
        );
    } else {
        palette.accent_hover = hsla(accent.h, accent.s, (accent.l - 0.07).max(0.24), 1.0);
        palette.accent_muted = hsla(accent.h, (accent.s * 0.70).min(0.80), 0.85, 1.0);
        palette.accent_surface = hsla(accent.h, (accent.s * 0.85).min(0.90), 0.93, 1.0);
        palette.accent_text = hsla(accent.h, accent.s, accent.l.min(0.42), 1.0);
    }
    palette.text_inverse = if luminance > 0.44 {
        rgb(0x141413).into()
    } else {
        rgb(0xffffff).into()
    };
}

/// Scales a base pixel spacing/padding measurement according to the active `UiDensity`.
pub fn density_px(compact: f32, default: f32, comfortable: f32) -> f32 {
    match active_ui_density() {
        UiDensity::Compact => compact,
        UiDensity::Default => default,
        UiDensity::Comfortable => comfortable,
    }
}

const fn density_to_u8(d: UiDensity) -> u8 {
    match d {
        UiDensity::Compact => 0,
        UiDensity::Default => 1,
        UiDensity::Comfortable => 2,
    }
}

const fn u8_to_density(v: u8) -> UiDensity {
    match v {
        0 => UiDensity::Compact,
        2 => UiDensity::Comfortable,
        _ => UiDensity::Default,
    }
}

const CARET_BLINKS_FOR: Duration = Duration::from_secs(5);

/// Removed lines of a `diff` code block get their own color, which the theme sets below.
pub fn color_removed_diff_lines() {
    let languages = LanguageRegistry::singleton();
    if let Some(mut diff) = languages.language("diff") {
        diff.highlights = diff.highlights.replace("@keyword", "@predictive").into();
        languages.register("diff", &diff);
    }
}

/// Applies Sage's active `SagePalette` tokens onto `gpui_component::Theme` and its Base tokens.
pub(super) fn apply_gpui_theme_tokens(global: &mut Theme, palette: &SagePalette) {
    global.font_family = UI_FONT_FAMILY.into();
    global.mono_font_family = MONO_FONT_FAMILY.into();
    let zoom = active_ui_zoom_factor();
    let base = f32::from(active_ui_font_size());
    global.font_size = px((base * zoom).clamp(9.0, 28.0));
    global.mono_font_size = px(((base - 1.0).max(11.0) * zoom).clamp(8.5, 26.0));
    global.radius = px(8.0);
    global.radius_lg = px(12.0);
    global.cursor_blink = CursorBlink::default().with_idle_timeout(CARET_BLINKS_FOR);
    let c = &mut global.colors;
    c.background = palette.card;
    c.foreground = palette.text_primary;
    c.muted = palette.surface_elevated;
    c.muted_foreground = palette.text_muted;
    c.table_head_foreground = palette.text_secondary;
    c.border = palette.hairline;
    c.input = if palette.is_dark {
        rgb(0x222225).into()
    } else {
        palette.hairline_strong
    };
    c.ring = palette.accent;
    c.caret = palette.text_primary;
    // EE3/P3-17: neutral OS-style blue-slate text selection token from SagePalette.
    c.selection = palette.selection_bg;
    c.accent = palette.row_hover;
    c.accent_foreground = palette.text_primary;
    c.primary = palette.accent;
    c.primary_hover = palette.accent_hover;
    c.primary_active = palette.accent_muted;
    c.primary_foreground = palette.text_inverse;
    c.button = palette.surface_elevated;
    c.button_hover = palette.row_selected;
    c.button_active = palette.row_pressed;
    c.button_foreground = palette.text_primary;
    c.button_primary = palette.accent;
    c.button_primary_hover = palette.accent_hover;
    c.button_primary_active = palette.accent_muted;
    c.button_primary_foreground = palette.text_inverse;
    c.secondary = palette.surface_elevated;
    c.secondary_hover = palette.row_selected;
    c.secondary_active = palette.row_pressed;
    c.secondary_foreground = palette.text_primary;
    c.button_secondary = palette.surface_elevated;
    c.button_secondary_hover = palette.row_selected;
    c.button_secondary_active = palette.row_pressed;
    c.button_secondary_foreground = palette.text_primary;
    c.switch = palette.row_selected;
    c.switch_thumb = palette.text_primary;
    c.sidebar = palette.window;
    c.sidebar_border = palette.hairline;
    c.sidebar_accent = palette.row_selected;
    c.sidebar_accent_foreground = palette.text_primary;
    c.sidebar_foreground = palette.text_secondary;
    c.title_bar = palette.window;
    c.title_bar_border = palette.hairline;
    c.popover = palette.popover;
    c.popover_foreground = palette.text_primary;
    c.group_box = palette.surface_elevated;
    c.group_box_foreground = palette.text_primary;
    c.list = palette.card;
    c.list_active = palette.row_selected;
    c.list_active_border = palette.hairline_strong;
    c.list_hover = palette.row_hover;
    c.tab_bar = palette.window;
    c.tab_active = palette.card;
    c.tab_active_foreground = palette.text_primary;
    c.tab_foreground = palette.text_muted;
    c.scrollbar = gpui::transparent_black();
    c.scrollbar_thumb = if palette.is_dark {
        hsla(240.0 / 360.0, 0.04, 1.0, 0.14)
    } else {
        hsla(240.0 / 360.0, 0.04, 0.0, 0.16)
    };
    c.scrollbar_thumb_hover = if palette.is_dark {
        hsla(240.0 / 360.0, 0.04, 1.0, 0.22)
    } else {
        hsla(240.0 / 360.0, 0.04, 0.0, 0.24)
    };
    c.danger = palette.danger;
    c.success = palette.success;
    c.warning = palette.warning;
    c.link = palette.accent_text;
    c.link_hover = palette.accent_hover;
    global.tokens = (&global.colors).into();
    global.tokens.accent = if palette.is_dark {
        palette.row_pressed
    } else {
        palette.row_selected
    }
    .into();
    let code_style = &mut Arc::make_mut(&mut global.highlight_theme).style;
    code_style.editor_background = Some(palette.card);
    code_style.syntax.predictive = serde_json::to_value(palette.danger)
        .and_then(|color| serde_json::from_value(serde_json::json!({ "color": color })))
        .ok();
    if !palette.is_dark {
        let gray = code_style.syntax.link_uri;
        code_style.syntax.comment = gray;
        code_style.syntax.comment_doc = gray;
    }
    if !HIGHLIGHT_ACTIVE_LINE.load(Ordering::Relaxed) {
        code_style.editor_active_line = None;
    }
}

/// Resting / hovered-or-dragged scrollbar thumb widths: hover only nudges the thumb from 4 to
/// 5px instead of Base's fat 6 -> 8px expansion.
pub const SCROLLBAR_THUMB_W: f32 = 4.0;
pub const SCROLLBAR_THUMB_HOVER_W: f32 = 5.0;
const SCROLLBAR_THUMB_INSET: f32 = 3.0;

/// Re-projects gpui-component's Base scrollbar theme with ultra-slim thumbs. Must run after
/// `Theme::sync_base`, which rebuilds the Base theme with default widths.
pub(super) fn apply_slim_scrollbars(cx: &mut gpui::App) {
    let base = gpui_base::Theme::global_mut(cx);
    let styles = base.scrollbar.styles().clone();
    let slim = |w: f32| {
        move |t: gpui_base::ScrollbarThumbStyle| t.width(px(w)).inset(px(SCROLLBAR_THUMB_INSET))
    };
    let styles = styles
        .thumb(slim(SCROLLBAR_THUMB_W))
        .thumb_hover(slim(SCROLLBAR_THUMB_HOVER_W))
        .thumb_active(slim(SCROLLBAR_THUMB_HOVER_W));
    base.scrollbar = base.scrollbar.clone().with_styles(styles);
}
