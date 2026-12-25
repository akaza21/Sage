//! Black-box contract tests for Wave 4 Lane 1 (`linear-palette`):
//!
//! Contracts locked in:
//! 1. Default dark theme equals exact Linear Charcoal tokens (`#09090A` window, `#121213` card,
//!    `#1A1A1B` elevated/subcard/composer, `#232325` selected) with the canonical Blue accent
//!    (`#4B8CE6` dark / `#2563EB` light, never Emerald green) and zero warm brown shift
//!    (`R <= B`) across every neutral surface, border, and text token.
//! 2. Legacy profiles (`accent = "#3898EC"`) and pre-Blue stored Emerald defaults upgrade to
//!    Blue once, while a re-picked accent, `DarkThemePreset` parsing, and live custom accent
//!    overrides are preserved.
//! 3. WCAG 2.1 AA contrast ratios (>= 4.5:1) pass on primary, body, secondary, muted, and
//!    placeholder text against canvas & elevated surfaces (and inverse text on accent), and
//!    `apply_sage_theme_preset` syncs `gpui_component::Theme` tokens with zero neon blue ring.

use std::sync::{Mutex, MutexGuard, PoisonError};

use gpui::{Hsla, Rgba, TestAppContext, rgb};
use gpui_component::Theme;
use sage_gpui::settings::CURATED_THEMES;
use sage_gpui::theme::{
    ACCENT_SWATCHES, DarkThemePreset, SagePalette, apply_sage_theme_preset,
    reset_appearance_tokens, swatch_for_hex, sync_appearance_tokens,
};
use sage_gpui::ui::project_letter_and_color;
use sage_workbench_store::{UiAppearance, UiTheme};

static APPEARANCE_TOKENS: Mutex<()> = Mutex::new(());

fn lock_default_appearance_tokens() -> MutexGuard<'static, ()> {
    let guard = APPEARANCE_TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    reset_appearance_tokens();
    guard
}

fn hsla_to_rgb_u8(color: Hsla) -> (u8, u8, u8) {
    let rgba: Rgba = color.into();
    (
        (rgba.r * 255.0).round() as u8,
        (rgba.g * 255.0).round() as u8,
        (rgba.b * 255.0).round() as u8,
    )
}

fn assert_hex(actual: Hsla, expected_hex: u32, label: &str) {
    let expected: Hsla = rgb(expected_hex).into();
    assert_eq!(
        hsla_to_rgb_u8(actual),
        hsla_to_rgb_u8(expected),
        "{label} must match #{expected_hex:06X}"
    );
}

fn srgb_channel_to_linear(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(color: Hsla) -> f64 {
    let (r, g, b) = hsla_to_rgb_u8(color);
    0.2126 * srgb_channel_to_linear(r)
        + 0.7152 * srgb_channel_to_linear(g)
        + 0.0722 * srgb_channel_to_linear(b)
}

fn contrast_ratio(fg: Hsla, bg: Hsla) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn default_dark_palette_matches_linear_charcoal_with_zero_warm_cast() {
    let _tokens = lock_default_appearance_tokens();
    let palettes = [
        SagePalette::dark(),
        SagePalette::linear_charcoal(),
        SagePalette::for_ui_theme(UiTheme::Dark),
        SagePalette::for_theme_and_preset(UiTheme::Dark, DarkThemePreset::default()),
    ];

    for p in palettes {
        assert!(p.is_dark);
        assert_hex(p.window, 0x09090a, "window");
        assert_hex(p.card, 0x121213, "card");
        assert_hex(p.surface_elevated, 0x1a1a1b, "surface_elevated");
        assert_hex(p.subcard, 0x1a1a1b, "subcard");
        assert_hex(p.composer, 0x1a1a1b, "composer");
        assert_hex(p.input_bg, 0x161617, "input_bg");
        assert_hex(p.row_selected, 0x232325, "row_selected");
        assert_hex(p.row_hover, 0x1c1c1e, "row_hover");
        assert_hex(p.row_pressed, 0x2a2a2d, "row_pressed");
        assert_hex(p.hairline, 0x222223, "hairline");
        assert_hex(p.hairline_strong, 0x2f2f32, "hairline_strong");
        assert_hex(p.text_primary, 0xececed, "text_primary");
        assert_hex(p.text_secondary, 0xa1a1a6, "text_secondary");
        assert_hex(p.accent, 0x4b8ce6, "accent");
        assert_hex(p.accent_hover, 0x6fa3eb, "accent_hover");
        assert!((p.accent_surface.a - 0.14).abs() < 0.01);

        for (name, color) in [
            ("window", p.window),
            ("card", p.card),
            ("surface_elevated", p.surface_elevated),
            ("input_bg", p.input_bg),
            ("row_hover", p.row_hover),
            ("row_selected", p.row_selected),
            ("row_pressed", p.row_pressed),
            ("hairline", p.hairline),
            ("hairline_strong", p.hairline_strong),
            ("text_primary", p.text_primary),
            ("text_secondary", p.text_secondary),
            ("text_muted", p.text_muted),
            ("text_dim", p.text_dim),
        ] {
            let (r, g, b) = hsla_to_rgb_u8(color);
            assert!(
                r <= g && g <= b,
                "{name} ({r},{g},{b}) must have zero warm brown cast (R <= G <= B)"
            );
        }
    }
}

#[test]
fn legacy_profiles_upgrade_to_linear_charcoal_while_preserving_preset_parsing() {
    assert_eq!(DarkThemePreset::default(), DarkThemePreset::Warm);
    assert_eq!(DarkThemePreset::CHARCOAL, DarkThemePreset::Warm);
    for (raw, expected) in [
        ("warm", DarkThemePreset::Warm),
        ("charcoal", DarkThemePreset::Warm),
        ("linear", DarkThemePreset::Warm),
        ("", DarkThemePreset::Warm),
        ("original", DarkThemePreset::Original),
        ("obsidian", DarkThemePreset::Original),
    ] {
        assert_eq!(DarkThemePreset::from_preset_str(raw), expected);
    }

    assert_eq!(ACCENT_SWATCHES[0].id, "blue");
    assert_eq!(
        (ACCENT_SWATCHES[0].dark_hex, ACCENT_SWATCHES[0].light_hex),
        ("#4B8CE6", "#2563EB")
    );
    assert_eq!(swatch_for_hex("#5E6AD2").map(|s| s.id), Some("indigo"));
    assert_eq!(swatch_for_hex("#3898EC").map(|s| s.id), Some("blue"));

    let _tokens = lock_default_appearance_tokens();
    let legacy_default = UiAppearance::default();
    sync_appearance_tokens(&legacy_default);
    let upgraded = SagePalette::for_theme_and_preset(
        legacy_default.theme,
        DarkThemePreset::from_preset_str(&legacy_default.dark_theme.preset),
    );
    assert_hex(upgraded.window, 0x09090a, "upgraded window");
    assert_hex(upgraded.card, 0x121213, "upgraded card");
    assert_hex(upgraded.accent, 0x4b8ce6, "upgraded default Blue accent");
    let light = SagePalette::for_ui_theme(UiTheme::Light);
    assert_hex(light.accent, 0x2563eb, "default light Blue accent");

    let mut custom = UiAppearance::default();
    custom.dark_theme.accent = "#34D399".to_owned();
    sync_appearance_tokens(&custom);
    let customized = SagePalette::for_ui_theme(UiTheme::Dark);
    assert_hex(customized.accent, 0x34d399, "explicit custom accent");

    // Clicking every Curated Theme applies its exact calibrated palette cleanly.
    for (id, exp_card, exp_accent, exp_hover) in [
        ("linear-charcoal", 0x121213, 0x4b8ce6, Some(0x6fa3eb)),
        ("obsidian", 0x070708, 0xa78bfa, None),
        ("warm-slate", 0x121213, 0x34d399, None),
        ("light", 0xffffff, 0x2563eb, Some(0x1451d8)),
        ("system", 0x121213, 0x4b8ce6, Some(0x6fa3eb)),
    ] {
        let curated = CURATED_THEMES.iter().find(|t| t.id == id).expect(id);
        let mut app = UiAppearance {
            theme: curated.ui_theme,
            ..UiAppearance::default()
        };
        app.dark_theme.preset = curated.dark_preset.as_preset_str().to_owned();
        app.dark_theme.accent = curated.dark_accent_hex.to_owned();
        app.light_theme.accent = curated.light_accent_hex.to_owned();
        sync_appearance_tokens(&app);
        let pal = SagePalette::for_theme_and_preset(curated.ui_theme, curated.dark_preset);
        assert_hex(pal.card, exp_card, id);
        assert_hex(pal.accent, exp_accent, id);
        if let Some(hover_hex) = exp_hover {
            assert_hex(pal.accent_hover, hover_hex, id);
        }
    }
    reset_appearance_tokens();
}

#[test]
fn linear_charcoal_and_light_pass_wcag_aa_contrast() {
    let _tokens = lock_default_appearance_tokens();
    let dark = SagePalette::linear_charcoal();
    for (bg_name, bg) in [
        ("window", dark.window),
        ("card", dark.card),
        ("surface_elevated", dark.surface_elevated),
    ] {
        for (fg_name, fg) in [
            ("text_primary", dark.text_primary),
            ("text_body", dark.text_body),
            ("text_secondary", dark.text_secondary),
            ("text_muted", dark.text_muted),
            ("text_placeholder", dark.text_placeholder),
        ] {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "dark {fg_name} on {bg_name} contrast {ratio:.2}:1 must be >= 4.5:1 (WCAG AA)"
            );
        }
    }
    let inv_ratio = contrast_ratio(dark.text_inverse, dark.accent);
    assert!(
        inv_ratio >= 4.5,
        "text_inverse on Blue accent contrast {inv_ratio:.2}:1 must be >= 4.5:1"
    );

    let light = SagePalette::light();
    for (fg_name, fg) in [
        ("text_primary", light.text_primary),
        ("text_body", light.text_body),
        ("text_secondary", light.text_secondary),
        ("text_muted", light.text_muted),
    ] {
        let ratio = contrast_ratio(fg, light.card);
        assert!(
            ratio >= 4.5,
            "light {fg_name} on card contrast {ratio:.2}:1 must be >= 4.5:1"
        );
    }

    for palette in [dark, SagePalette::original_dark(), light] {
        let sent_message = palette.card.blend(palette.accent_surface);
        for text in [palette.text_primary, palette.text_secondary] {
            assert!(contrast_ratio(text, sent_message) >= 4.5);
        }
    }
}

#[test]
fn a_project_mark_comes_from_the_name_and_is_readable_in_every_theme() {
    let _tokens = lock_default_appearance_tokens();
    let dark = SagePalette::linear_charcoal();
    let mark = |name| project_letter_and_color(name, &dark);
    assert_eq!(mark(".émile"), mark(".émile"));
    assert_eq!((mark(".émile").0, mark("🎉").0), ("É".into(), "#".into()));
    assert_ne!(mark("Relay").1, mark("Atlas").1);
    for palette in [dark, SagePalette::original_dark(), SagePalette::light()] {
        for color in palette.project_marks {
            let tile = palette.row_selected.blend(palette.fill_soft);
            assert!(contrast_ratio(color, tile) >= 4.5);
        }
    }
}

#[gpui::test]
fn gpui_component_theme_syncs_linear_charcoal_without_bright_blue_ring(cx: &mut TestAppContext) {
    let _tokens = lock_default_appearance_tokens();
    cx.update(|cx| {
        gpui_component::init(cx);
        apply_sage_theme_preset(UiTheme::Dark, DarkThemePreset::Warm, None, cx);
        let theme = Theme::global(cx);
        assert_hex(theme.colors.sidebar, 0x09090a, "theme.sidebar");
        assert_hex(theme.colors.background, 0x121213, "theme.background");
        assert_hex(theme.colors.secondary, 0x1a1a1b, "theme.secondary");
        assert_hex(theme.colors.popover, 0x1a1a1b, "theme.popover");
        assert_hex(theme.colors.muted, 0x1a1a1b, "theme.muted");
        assert_hex(theme.colors.border, 0x222223, "theme.border");
        assert_hex(theme.colors.ring, 0x2f2f32, "theme.ring (no neon blue)");
        assert_hex(theme.colors.primary, 0x4b8ce6, "theme.primary");
        assert_eq!(theme.colors.scrollbar.a, 0.0, "transparent scrollbar track");
        assert!(theme.colors.scrollbar_thumb.a > 0.0 && theme.colors.scrollbar_thumb.a <= 0.2);
    });
}
