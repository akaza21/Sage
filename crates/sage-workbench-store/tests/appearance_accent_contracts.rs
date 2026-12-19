//! Black-box contract for the canonical Blue default accent in `settings.db`.
//!
//! Contracts locked in:
//! 1. Fresh profiles default to Blue (`#4B8CE6` dark / `#2563EB` light).
//! 2. Profiles saved before the Blue default (legacy sky blue, Emerald `#34D399` / `#059669`, or
//!    Linear Indigo `#5E6AD2` / `#4F5BD5`) read back as Blue once, and the same legacy accent
//!    re-picked after that upgrade (saved at the current `accentVersion`) is kept as chosen.

use sage_workbench_store::{SettingsStore, UiAppearance};

#[test]
fn default_accent_is_blue_and_pre_blue_defaults_upgrade_once() {
    let dir = std::env::temp_dir().join(format!("sage-accent-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("sage.db");
    let blue = ("#4B8CE6", "#2563EB");
    let accents = |a: &UiAppearance| (a.dark_theme.accent.clone(), a.light_theme.accent.clone());

    let store = SettingsStore::open(&db).unwrap();
    let fresh = store.ui_appearance().unwrap();
    assert_eq!(accents(&fresh), (blue.0.into(), blue.1.into()));
    assert_eq!(
        accents(&UiAppearance::default()),
        (blue.0.into(), blue.1.into())
    );
    drop(store);

    for (dark, light) in [
        ("#34D399", "#059669"),
        ("#3898EC", "#2563EB"),
        ("#5E6AD2", "#4F5BD5"),
    ] {
        let prefs = format!(
            r##"{{"darkTheme":{{"preset":"warm","background":"#151514","foreground":"#F4F3EF","accent":"{dark}"}},"lightTheme":{{"preset":"default","background":"#FFFFFF","foreground":"#111114","accent":"{light}"}}}}"##
        );
        let raw = rusqlite::Connection::open(&db).unwrap();
        raw.execute(
            "INSERT INTO ui_appearance(singleton, font_size, density, theme, preferences_json)
             VALUES (1, 14, 'comfortable', 'dark', ?1)
             ON CONFLICT(singleton) DO UPDATE SET preferences_json = excluded.preferences_json",
            [prefs],
        )
        .unwrap();
        drop(raw);
        let store = SettingsStore::open(&db).unwrap();
        let upgraded = store.ui_appearance().unwrap();
        assert_eq!(
            accents(&upgraded),
            (blue.0.into(), blue.1.into()),
            "{dark}/{light}"
        );

        let mut repicked = upgraded;
        repicked.dark_theme.accent = dark.into();
        repicked.light_theme.accent = light.into();
        store.set_ui_appearance(repicked).unwrap();
        let kept = SettingsStore::open(&db).unwrap().ui_appearance().unwrap();
        assert_eq!(accents(&kept), (dark.into(), light.into()), "re-pick kept");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
