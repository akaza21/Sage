//! Black-box contract tests for Wave 2 Lane D (`settings-paseo`):
//!
//! Contracts locked in:
//! 1. Custom accent color, interface density (`Compact` / `Default` / `Comfortable`), and UI font
//!    size round-trip through real SQLite `SettingsStore` and apply live to `SagePalette`.
//! 2. Per-harness enablement persists through `SettingsStore::set_harness_enabled`, and
//!    `default_selector_harnesses` admits only usable enabled branded (or custom ACP) harnesses,
//!    never uninstalled or generic-robot (`brand: None`) entries.
//! 3. `OnboardingStep` enforces the 3-step Paseo-inspired flow (`Welcome -> Harnesses -> Launch`)
//!    with clean Forward/Back boundaries and onboarding completion persistence.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AppContext as _, TestAppContext};
use sage_domain::harness::{
    HarnessBrand, HarnessDefinition, HarnessSignIn, HarnessTransport, HarnessUnavailableReason,
    OfferedAuthKind, OfferedAuthMethod,
};
use sage_gpui::agent::{composer_bar_harnesses, transcript_display_prefs};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::settings::{OnboardingStep, default_selector_harnesses};
use sage_gpui::state::WorkbenchState;
use sage_gpui::theme::{
    ACCENT_SWATCHES, DarkThemePreset, SagePalette, active_accent_hex, active_ui_density,
    active_ui_font_size, density_px, reset_appearance_tokens, swatch_for_hex,
    sync_appearance_tokens,
};
use sage_workbench_store::{
    ConversationWidth, SettingsStore, ToolTurnDisplay, TranscriptDisplayPrefs, UiAppearance,
    UiDensity, UiTheme,
};
use uuid::Uuid;

fn temp_settings_db(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("sage-paseo-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let db = dir.join("settings.db");
    (dir, db)
}

fn harness_fixture(
    id: &str,
    name: &str,
    install_state: &str,
    source: &str,
    brand: Option<HarnessBrand>,
    unavailable_reason: Option<HarnessUnavailableReason>,
    needs_auth: bool,
) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: install_state.into(),
        source: source.into(),
        transport: HarnessTransport::Acp,
        binding_id: (install_state == "available").then(|| format!("{id}-acp")),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.0.0".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason,
        sign_in: needs_auth.then(|| HarnessSignIn {
            command: format!("{id} login"),
            hint: "Sign in".into(),
            status_check: None,
            offered_methods: Some(vec![OfferedAuthMethod {
                id: "login".into(),
                name: "Login".into(),
                description: None,
                kind: OfferedAuthKind::Terminal,
                terminal_args: Vec::new(),
                env_var: None,
            }]),
        }),
        brand,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

#[test]
fn persisted_accent_density_and_live_palette_contract() {
    let (dir, db) = temp_settings_db("appearance");
    let store = SettingsStore::open(&db).expect("open settings store");

    let initial = store.ui_appearance().expect("default appearance");
    assert_eq!(initial.density, UiDensity::Default);
    assert_eq!(initial.font_size, 14);
    assert!(initial.disabled_harnesses.is_empty());

    let emerald = ACCENT_SWATCHES
        .iter()
        .find(|sw| sw.id == "emerald")
        .expect("emerald swatch");
    let mut updated = initial;
    updated.theme = UiTheme::Dark;
    updated.font_size = 15;
    updated.density = UiDensity::Compact;
    updated.conversation_width = ConversationWidth::Wide;
    updated.show_context_usage = false;
    updated.reduced_motion = true;
    updated.dark_theme.accent = emerald.dark_hex.to_owned();
    updated.light_theme.accent = emerald.light_hex.to_owned();

    let saved = store.set_ui_appearance(updated).expect("save appearance");
    assert_eq!(saved.density, UiDensity::Compact);
    assert_eq!(saved.font_size, 15);
    assert_eq!(saved.dark_theme.accent, emerald.dark_hex);
    assert_eq!(saved.light_theme.accent, emerald.light_hex);

    // Reopen from disk to prove SQLite persistence across restarts.
    drop(store);
    let reopened = SettingsStore::open(&db).expect("reopen settings store");
    let loaded = reopened.ui_appearance().expect("reload appearance");
    assert_eq!(loaded.density, UiDensity::Compact);
    assert_eq!(loaded.font_size, 15);
    assert_eq!(loaded.conversation_width, ConversationWidth::Wide);
    assert!(!loaded.show_context_usage);
    assert!(loaded.reduced_motion);
    assert_eq!(loaded.dark_theme.accent, emerald.dark_hex);
    assert_eq!(
        swatch_for_hex(&loaded.dark_theme.accent).map(|s| s.id),
        Some("emerald")
    );

    // Comfortable density also round-trips cleanly.
    let mut comfy = loaded.clone();
    comfy.density = UiDensity::Comfortable;
    let saved_comfy = reopened.set_ui_appearance(comfy).expect("save comfortable");
    assert_eq!(saved_comfy.density, UiDensity::Comfortable);
    assert_eq!(
        reopened.ui_appearance().expect("reload comfy").density,
        UiDensity::Comfortable
    );

    // Invalid hex values are rejected at the store boundary.
    let mut bad = UiAppearance::default();
    bad.dark_theme.accent = "not-a-hex".to_owned();
    assert!(reopened.set_ui_appearance(bad).is_err());

    // Live theme tokens apply persisted accent, font size, and density to `SagePalette`.
    reset_appearance_tokens();
    let default_dark = SagePalette::for_theme_and_preset(UiTheme::Dark, DarkThemePreset::Warm);
    sync_appearance_tokens(&loaded);
    assert_eq!(active_ui_font_size(), 15);
    assert_eq!(active_ui_density(), UiDensity::Compact);
    assert_eq!(density_px(10.0, 14.0, 16.0), 10.0);
    assert_eq!(active_accent_hex(true).as_deref(), Some(emerald.dark_hex));
    assert_eq!(active_accent_hex(false).as_deref(), Some(emerald.light_hex));

    let emerald_dark = SagePalette::for_theme_and_preset(UiTheme::Dark, DarkThemePreset::Warm);
    assert_ne!(
        emerald_dark.accent, default_dark.accent,
        "custom accent must update SagePalette.accent live"
    );
    reset_appearance_tokens();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn harness_enablement_and_default_selector_filtering_contract() {
    let (dir, db) = temp_settings_db("harnesses");
    let store = SettingsStore::open(&db).expect("open settings store");

    let defs = vec![
        harness_fixture(
            "antigravity",
            "Antigravity",
            "available",
            "curated",
            Some(HarnessBrand::Antigravity),
            None,
            false,
        ),
        harness_fixture(
            "codex",
            "Codex",
            "available",
            "curated",
            Some(HarnessBrand::Codex),
            None,
            false,
        ),
        harness_fixture(
            "claude-code",
            "Claude Code",
            "available",
            "curated",
            Some(HarnessBrand::Claude),
            None,
            true,
        ),
        harness_fixture(
            "opencode",
            "OpenCode",
            "notInstalled",
            "curated",
            Some(HarnessBrand::OpenCode),
            None,
            false,
        ),
        // Screenshot 8 regression: uninstalled / observation-only generic-robot entries.
        harness_fixture(
            "cursor-agent",
            "Cursor Agent",
            "unavailable",
            "curated",
            None,
            Some(HarnessUnavailableReason::ObservationOnly),
            false,
        ),
        harness_fixture(
            "gemini-cli",
            "Gemini CLI",
            "unavailable",
            "curated",
            None,
            Some(HarnessUnavailableReason::ObservationOnly),
            false,
        ),
        // Explicitly user-configured ready custom ACP agent IS admitted.
        harness_fixture(
            "custom-local",
            "Local Agent",
            "available",
            "custom",
            None,
            None,
            false,
        ),
    ];

    let initial_ids: Vec<&str> = default_selector_harnesses(&defs, &[])
        .into_iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(
        initial_ids,
        vec!["antigravity", "claude-code", "codex", "custom-local"],
        "Default Harness selector must omit uninstalled & generic-robot observation-only CLIs"
    );

    // Disabling a harness persists in SQLite and hides it from the quick selector.
    let disabled = store
        .set_harness_enabled("codex", false)
        .expect("disable codex");
    assert_eq!(disabled, vec!["codex".to_owned()]);
    assert_eq!(
        store.disabled_harnesses().expect("read disabled"),
        vec!["codex".to_owned()]
    );
    assert!(
        !store
            .ui_appearance()
            .expect("read appearance")
            .is_harness_enabled("codex")
    );

    let after_disable: Vec<&str> = default_selector_harnesses(&defs, &disabled)
        .into_iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(
        after_disable,
        vec!["antigravity", "claude-code", "custom-local"]
    );

    // Re-enabling restores visibility cleanly; invalid harness IDs fail closed.
    let reenabled = store
        .set_harness_enabled("codex", true)
        .expect("re-enable codex");
    assert!(reenabled.is_empty());
    assert!(store.set_harness_enabled("BAD ID!", false).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn three_step_onboarding_state_progression_contract() {
    let (dir, db) = temp_settings_db("onboarding");
    let store = SettingsStore::open(&db).expect("open settings store");

    assert_eq!(OnboardingStep::COUNT, 3);
    let step1 = OnboardingStep::default();
    assert_eq!(step1, OnboardingStep::Welcome);
    assert!(step1.is_first());
    assert!(!step1.is_last());
    assert_eq!(step1.number(), 1);
    assert_eq!(step1.prev(), None);

    let step2 = step1.next().expect("Welcome -> Harnesses");
    assert_eq!(step2, OnboardingStep::Harnesses);
    assert_eq!(step2.number(), 2);
    assert_eq!(step2.prev(), Some(OnboardingStep::Welcome));

    let step3 = step2.next().expect("Harnesses -> Launch");
    assert_eq!(step3, OnboardingStep::Launch);
    assert!(!step3.is_first());
    assert!(step3.is_last());
    assert_eq!(step3.number(), 3);
    assert_eq!(step3.next(), None);
    assert_eq!(step3.prev(), Some(OnboardingStep::Harnesses));

    for (idx, step) in OnboardingStep::ALL.into_iter().enumerate() {
        assert_eq!(step.index(), idx);
        assert_eq!(OnboardingStep::from_index(idx), step);
        assert!(!step.short_label().is_empty());
        assert!(!step.title().is_empty());
    }

    assert!(!store.onboarding_completed().expect("initial onboarding"));
    store
        .set_onboarding_completed(true)
        .expect("complete onboarding");
    assert!(store.onboarding_completed().expect("completed onboarding"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn transcript_display_prefs_sqlite_round_trip_contract() {
    let (dir, db) = temp_settings_db("transcript-display");
    let store = SettingsStore::open(&db).expect("open settings store");

    let defaults = store
        .transcript_display_prefs()
        .expect("default transcript prefs");
    assert_eq!(defaults.tool_turn_display, ToolTurnDisplay::Collapsed);
    assert!(!defaults.hide_thinking_blocks);
    assert!(!defaults.auto_expand_reasoning);
    assert!(defaults.collapse_completed_tool_turns);
    assert!(defaults.show_chat_outline);

    let custom = TranscriptDisplayPrefs {
        tool_turn_display: ToolTurnDisplay::Grouped,
        hide_thinking_blocks: true,
        auto_expand_reasoning: true,
        collapse_completed_tool_turns: false,
        show_chat_outline: false,
    };
    let saved = store
        .set_transcript_display_prefs(custom)
        .expect("save transcript prefs");
    assert_eq!(saved, custom);

    drop(store);
    let reopened = SettingsStore::open(&db).expect("reopen settings store");
    assert_eq!(
        reopened
            .transcript_display_prefs()
            .expect("reload transcript prefs"),
        custom
    );

    let expanded = TranscriptDisplayPrefs {
        tool_turn_display: ToolTurnDisplay::Expanded,
        ..custom
    };
    reopened
        .set_transcript_display_prefs(expanded)
        .expect("save expanded mode");
    assert_eq!(
        reopened
            .transcript_display_prefs()
            .expect("reload expanded mode")
            .tool_turn_display,
        ToolTurnDisplay::Expanded
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn workbench_transcript_display_and_composer_disabled_harnesses_contract(cx: &mut TestAppContext) {
    let profile = std::env::temp_dir().join(format!("sage-paseo-live-{}", Uuid::new_v4()));
    fs::create_dir_all(&profile).expect("create temp profile");

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let notifications = Rc::new(Cell::new(0usize));
    let notify_counter = Rc::clone(&notifications);
    let _sub = cx.update(|cx| {
        cx.observe(&state, move |_, _| {
            notify_counter.set(notify_counter.get() + 1);
        })
    });

    let updated = TranscriptDisplayPrefs {
        tool_turn_display: ToolTurnDisplay::Expanded,
        hide_thinking_blocks: true,
        auto_expand_reasoning: true,
        collapse_completed_tool_turns: false,
        show_chat_outline: false,
    };

    state.update(cx, |s, cx| {
        assert_eq!(s.transcript_display, TranscriptDisplayPrefs::default());
        assert!(s.disabled_harnesses.is_empty());

        s.set_transcript_display(updated, cx);
        assert_eq!(s.transcript_display, updated);

        let disabled = s
            .set_harness_enabled("codex", false, cx)
            .expect("disable codex live");
        assert_eq!(disabled, vec!["codex".to_owned()]);
        assert_eq!(s.disabled_harnesses, vec!["codex".to_owned()]);
    });
    cx.run_until_parked();
    assert!(
        notifications.get() >= 1,
        "WorkbenchState::set_transcript_display / set_harness_enabled must notify observers live"
    );

    // Reopen from disk to prove WorkbenchState hydrates both prefs at startup.
    let reopened_runtime = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    let reopened = cx.new(|_| WorkbenchState::new(reopened_runtime));
    reopened.read_with(cx, |s, _| {
        assert_eq!(s.transcript_display, updated);
        assert_eq!(s.disabled_harnesses, vec!["codex".to_owned()]);
    });

    // Verify transcript display rules & user-click overrides across modes (O5: running + completed).
    let collapsed = TranscriptDisplayPrefs::default();
    assert!(transcript_display_prefs::should_collapse_turn_work(
        collapsed
    ));
    assert_eq!(
        transcript_display_prefs::turn_work_summary_label(true, 1_000, 7_000, 3),
        "Working for 6s · 3 actions"
    );
    assert_eq!(
        transcript_display_prefs::turn_work_summary_label(false, 1_000, 7_000, 3),
        "Worked for 6s · 3 actions"
    );

    let grouped = TranscriptDisplayPrefs {
        tool_turn_display: ToolTurnDisplay::Grouped,
        collapse_completed_tool_turns: false,
        ..collapsed
    };
    assert!(!transcript_display_prefs::should_collapse_turn_work(
        grouped
    ));
    assert!(!transcript_display_prefs::default_tool_group_expanded(
        grouped, false
    ));
    assert!(!transcript_display_prefs::default_shell_expanded(grouped));

    assert!(transcript_display_prefs::default_thought_expanded(updated));
    assert!(transcript_display_prefs::default_tool_group_expanded(
        updated, false
    ));
    assert!(transcript_display_prefs::default_shell_expanded(updated));

    let mut overrides = HashMap::new();
    let def_open = transcript_display_prefs::default_shell_expanded(updated);
    assert!(transcript_display_prefs::resolve_disclosure(
        &overrides, "s1", def_open
    ));
    transcript_display_prefs::toggle_disclosure(&mut overrides, "s1", def_open);
    assert!(
        !transcript_display_prefs::resolve_disclosure(&overrides, "s1", def_open),
        "explicit user click must collapse an Expanded-mode shell card"
    );
    // L-S9: a failed shell card surfaces its first error line, never the exit-code trailer.
    for (output, line) in [
        (
            "\n  error[E0425]: x\nmore\nCommand exited with code 101",
            Some("error[E0425]: x"),
        ),
        ("\nCommand exited with code 1\n", None),
    ] {
        assert_eq!(transcript_display_prefs::shell_error_line(output), line);
    }

    // Verify Composer harness bar filters out user-disabled harnesses.
    let defs = vec![
        harness_fixture(
            "claude-code",
            "Claude Code",
            "available",
            "curated",
            Some(HarnessBrand::Claude),
            None,
            false,
        ),
        harness_fixture(
            "codex",
            "Codex",
            "available",
            "curated",
            Some(HarnessBrand::Codex),
            None,
            false,
        ),
        harness_fixture(
            "antigravity",
            "Antigravity",
            "available",
            "curated",
            Some(HarnessBrand::Antigravity),
            None,
            false,
        ),
    ];
    let bar_ids: Vec<&str> = composer_bar_harnesses(&defs, &["codex".into()], Some("antigravity"))
        .into_iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(bar_ids, vec!["claude-code", "antigravity"]);

    let _ = fs::remove_dir_all(&profile);
}
