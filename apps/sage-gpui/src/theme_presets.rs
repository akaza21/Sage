//! Curated accent color swatches, hex-to-HSLA palette derivation, and live atomic
//! appearance tokens (accent color, UI font size, interface density).

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use gpui::{Hsla, hsla, rgb};
use sage_workbench_store::{UiAppearance, UiDensity};

use super::SagePalette;

const ACCENT_SET_BIT: u32 = 0x0100_0000;

static ACTIVE_DARK_ACCENT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_LIGHT_ACCENT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_UI_FONT_SIZE: AtomicU8 = AtomicU8::new(14);
static ACTIVE_UI_DENSITY: AtomicU8 = AtomicU8::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentSwatch {
    pub id: &'static str,
    pub label: &'static str,
    pub dark_hex: &'static str,
    pub light_hex: &'static str,
}

/// Curated Linear / T3 Code / Sage accent color swatches with tuned dark & light hex values.
pub const ACCENT_SWATCHES: &[AccentSwatch] = &[
    AccentSwatch {
        id: "blue",
        label: "Blue",
        dark_hex: "#3898EC",
        light_hex: "#2563EB",
    },
    AccentSwatch {
        id: "indigo",
        label: "Indigo",
        dark_hex: "#6E7BF2",
        light_hex: "#4F46E5",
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

pub fn swatch_for_hex(hex: &str) -> Option<&'static AccentSwatch> {
    let upper = hex.trim().to_ascii_uppercase();
    if upper == "#4C9DF3" {
        return ACCENT_SWATCHES.first();
    }
    ACCENT_SWATCHES
        .iter()
        .find(|sw| sw.dark_hex == upper || sw.light_hex == upper)
}

pub fn sync_appearance_tokens(appearance: &UiAppearance) {
    let dark_val = parse_hex_rgb(&appearance.dark_theme.accent)
        .map(|v| ACCENT_SET_BIT | v)
        .unwrap_or(0);
    let light_val = parse_hex_rgb(&appearance.light_theme.accent)
        .map(|v| ACCENT_SET_BIT | v)
        .unwrap_or(0);
    ACTIVE_DARK_ACCENT.store(dark_val, Ordering::Relaxed);
    ACTIVE_LIGHT_ACCENT.store(light_val, Ordering::Relaxed);
    ACTIVE_UI_FONT_SIZE.store(appearance.font_size.clamp(12, 18), Ordering::Relaxed);
    ACTIVE_UI_DENSITY.store(density_to_u8(appearance.density), Ordering::Relaxed);
}

pub fn reset_appearance_tokens() {
    ACTIVE_DARK_ACCENT.store(0, Ordering::Relaxed);
    ACTIVE_LIGHT_ACCENT.store(0, Ordering::Relaxed);
    ACTIVE_UI_FONT_SIZE.store(14, Ordering::Relaxed);
    ACTIVE_UI_DENSITY.store(density_to_u8(UiDensity::Default), Ordering::Relaxed);
}

pub fn active_ui_font_size() -> u8 {
    ACTIVE_UI_FONT_SIZE.load(Ordering::Relaxed).clamp(12, 18)
}

pub fn active_ui_density() -> UiDensity {
    u8_to_density(ACTIVE_UI_DENSITY.load(Ordering::Relaxed))
}

pub fn active_accent_hex(is_dark: bool) -> Option<String> {
    let raw = if is_dark {
        ACTIVE_DARK_ACCENT.load(Ordering::Relaxed)
    } else {
        ACTIVE_LIGHT_ACCENT.load(Ordering::Relaxed)
    };
    (raw & ACCENT_SET_BIT != 0).then(|| format_rgb_hex(raw))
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
    apply_accent_rgb(palette, raw & 0x00FF_FFFF);
}

pub fn apply_accent_hex(palette: &mut SagePalette, hex: &str) -> bool {
    let Some(val) = parse_hex_rgb(hex) else {
        return false;
    };
    apply_accent_rgb(palette, val);
    true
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
        palette.accent_surface = hsla(accent.h, accent.s, accent.l.clamp(0.45, 0.65), 0.15);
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
