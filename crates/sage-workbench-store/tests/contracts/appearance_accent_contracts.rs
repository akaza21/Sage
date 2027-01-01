use sage_workbench_store::{
    DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT, SettingsStore, UiAppearance,
    step_ui_zoom_pct,
};

#[test]
fn default_accent_is_blue_and_pre_blue_defaults_upgrade_once() {
    let dir = sage_test_support::TestTempDir::new("sage-accent");
    let db = dir.join("sage.db");
    let blue = ("#4B8CE6", "#2563EB");
    let accents = |a: &UiAppearance| (a.dark_theme.accent.clone(), a.light_theme.accent.clone());

    let store = SettingsStore::open(&db).unwrap();
    let fresh = store.ui_appearance().unwrap();
    assert_eq!(accents(&fresh), (blue.0.into(), blue.1.into()));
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
}

#[test]
fn ui_zoom_pct_defaults_clamps_validates_and_persists_across_reopen() {
    let dir = sage_test_support::TestTempDir::new("sage-ui-zoom");
    let db = dir.join("sage.db");
    let load = || {
        SettingsStore::open(&db)
            .unwrap()
            .ui_appearance()
            .unwrap()
            .zoom_pct
    };
    assert_eq!(load(), DEFAULT_UI_ZOOM_PCT);

    for (label, prefs) in [
        ("missing", r#"{"fontSize":14}"#),
        ("corrupt", r#"{"fontSize":14,"zoomPct":300}"#),
    ] {
        let raw = rusqlite::Connection::open(&db).unwrap();
        raw.execute(
            "INSERT INTO ui_appearance(singleton, font_size, density, theme, preferences_json)
             VALUES (1, 14, 'comfortable', 'dark', ?1)
             ON CONFLICT(singleton) DO UPDATE SET preferences_json = excluded.preferences_json",
            [prefs],
        )
        .unwrap();
        drop(raw);
        assert_eq!(load(), DEFAULT_UI_ZOOM_PCT, "{label}");
    }

    let store = SettingsStore::open(&db).unwrap();
    let with_zoom = |zoom_pct| UiAppearance {
        zoom_pct,
        ..UiAppearance::default()
    };
    for bad in [70, 160] {
        assert!(store.set_ui_appearance(with_zoom(bad)).is_err(), "{bad}");
    }
    for valid in [MIN_UI_ZOOM_PCT, 120, MAX_UI_ZOOM_PCT] {
        assert_eq!(
            store.set_ui_appearance(with_zoom(valid)).unwrap().zoom_pct,
            valid
        );
        assert_eq!(load(), valid, "{valid}");
    }
    for (cur, delta, want) in [
        (100, 1, 110),
        (100, -1, 90),
        (MIN_UI_ZOOM_PCT, -1, MIN_UI_ZOOM_PCT),
        (MAX_UI_ZOOM_PCT, 1, MAX_UI_ZOOM_PCT),
        (50, 1, 90),
        (300, -1, 140),
    ] {
        assert_eq!(step_ui_zoom_pct(cur, delta), want, "({cur}, {delta})");
    }
}
