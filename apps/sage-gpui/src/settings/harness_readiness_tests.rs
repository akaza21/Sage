//! Black-box contract tests for Settings Harnesses (S-12) and modal sizing (S-32).
//!
//! Contracts locked in:
//! 1. `resolve_displayed_default_harness_id` picks at most one eligible installed harness,
//!    never marks uninstalled/disabled/needs-setup harnesses as default, and preserves an
//!    explicit configured default even if transient selection changed.
//! 2. `classify_harness_auth` reports `SignedIn` for ready authenticated harnesses (including
//!    live quota) and `NeedsSignIn` only when authentication is actually required.
//! 3. `summarize_harnesses` accurately counts ready/detecting/needs-attention/not-installed
//!    visible harnesses, and `settings_modal_dimensions` scales responsively within bounds.

use sage_acp_service::{HarnessQuotaDto, ProviderUsageSummaryDto};
use sage_domain::harness::{
    HarnessBrand, HarnessDefinition, HarnessSignIn, HarnessTransport, HarnessUnavailableReason,
    OfferedAuthKind, OfferedAuthMethod,
};

use super::{
    HarnessAuthDisplay, HarnessSummaryCounts, classify_harness_auth, classify_harness_readiness,
    resolve_displayed_default_harness_id, settings_modal_dimensions, summarize_harnesses,
};

fn make_harness(
    id: &str,
    name: &str,
    install_state: &str,
    brand: Option<HarnessBrand>,
    sign_in: Option<HarnessSignIn>,
    unavailable_reason: Option<HarnessUnavailableReason>,
) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        install_state: install_state.into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: (install_state == "available").then(|| format!("{id}-acp")),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: (install_state == "available").then(|| "1.0.0".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason,
        sign_in,
        brand,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: (install_state == "available").then(|| format!("/bin/{id}")),
        binary_source: None,
        install_command: None,
        config_dir_env_var: None,
    }
}

fn static_sign_in(cmd: &str, needs_auth: bool) -> HarnessSignIn {
    HarnessSignIn {
        command: cmd.into(),
        hint: "Sign in".into(),
        status_check: None,
        offered_methods: needs_auth.then(|| {
            vec![OfferedAuthMethod {
                id: "oauth".into(),
                name: "OAuth".into(),
                description: None,
                kind: OfferedAuthKind::Terminal,
                terminal_args: Vec::new(),
                env_var: None,
            }]
        }),
    }
}

#[test]
fn displayed_default_never_targets_uninstalled_and_preserves_configured_default() {
    let harnesses = vec![
        make_harness(
            "antigravity",
            "Antigravity",
            "available",
            Some(HarnessBrand::Antigravity),
            Some(static_sign_in("agy login", false)),
            None,
        ),
        make_harness(
            "codex",
            "Codex",
            "available",
            Some(HarnessBrand::Codex),
            Some(static_sign_in("codex login", false)),
            None,
        ),
        make_harness(
            "claude-code",
            "Claude Code",
            "notInstalled",
            Some(HarnessBrand::Claude),
            Some(static_sign_in("claude auth login", false)),
            None,
        ),
        make_harness(
            "gemini-cli",
            "Gemini CLI",
            "unavailable",
            None,
            Some(static_sign_in("gemini", false)),
            Some(HarnessUnavailableReason::ObservationOnly),
        ),
    ];

    // Uninstalled configured default must NEVER receive the Default badge; falls back to active.
    assert_eq!(
        resolve_displayed_default_harness_id(
            &harnesses,
            &[],
            Some("claude-code"),
            Some("antigravity"),
        ),
        Some("antigravity")
    );

    // Explicit configured default is preserved even if transient selected_harness_id jumped to codex.
    assert_eq!(
        resolve_displayed_default_harness_id(&harnesses, &[], Some("antigravity"), Some("codex")),
        Some("antigravity")
    );

    // Disabling the configured default falls back to the next eligible installed harness.
    let disabled = vec!["antigravity".to_owned()];
    assert_eq!(
        resolve_displayed_default_harness_id(
            &harnesses,
            &disabled,
            Some("antigravity"),
            Some("antigravity"),
        ),
        Some("codex")
    );

    // When nothing is installed, no harness gets the Default badge.
    let only_uninstalled = vec![harnesses[2].clone(), harnesses[3].clone()];
    assert_eq!(
        resolve_displayed_default_harness_id(
            &only_uninstalled,
            &[],
            Some("claude-code"),
            Some("claude-code"),
        ),
        None
    );
}

#[test]
fn harness_auth_display_and_summary_counts_reflect_real_state() {
    let antigravity = make_harness(
        "antigravity",
        "Antigravity",
        "available",
        Some(HarnessBrand::Antigravity),
        Some(static_sign_in("agy login", false)),
        None,
    );
    let pi_needs_auth = make_harness(
        "pi",
        "Pi",
        "available",
        Some(HarnessBrand::Pi),
        Some(static_sign_in("pi", true)),
        None,
    );
    let gemini_setup = make_harness(
        "gemini-cli",
        "Gemini CLI",
        "unavailable",
        None,
        Some(static_sign_in("gemini", false)),
        Some(HarnessUnavailableReason::ObservationOnly),
    );
    let claude_missing = make_harness(
        "claude-code",
        "Claude Code",
        "notInstalled",
        Some(HarnessBrand::Claude),
        Some(static_sign_in("claude auth login", false)),
        None,
    );
    let custom_no_auth = make_harness("custom-acp", "My ACP", "available", None, None, None);

    let usage = ProviderUsageSummaryDto {
        quotas: vec![HarnessQuotaDto {
            harness_id: "antigravity-acp".into(),
            plan: Some("Pro".into()),
            limit_reached: false,
            remaining_credits: None,
            updated_at_ms: 1,
            windows: Vec::new(),
        }],
        providers: Vec::new(),
        updated_at_ms: 1,
    };

    assert_eq!(
        classify_harness_auth(
            &antigravity,
            classify_harness_readiness(&antigravity),
            Some(&usage)
        ),
        HarnessAuthDisplay::SignedIn
    );
    assert_eq!(
        classify_harness_auth(
            &pi_needs_auth,
            classify_harness_readiness(&pi_needs_auth),
            Some(&usage)
        ),
        HarnessAuthDisplay::NeedsSignIn
    );
    assert_eq!(
        classify_harness_auth(
            &gemini_setup,
            classify_harness_readiness(&gemini_setup),
            Some(&usage)
        ),
        HarnessAuthDisplay::None
    );
    assert_eq!(
        classify_harness_auth(
            &claude_missing,
            classify_harness_readiness(&claude_missing),
            Some(&usage)
        ),
        HarnessAuthDisplay::None
    );
    assert_eq!(
        classify_harness_auth(
            &custom_no_auth,
            classify_harness_readiness(&custom_no_auth),
            Some(&usage)
        ),
        HarnessAuthDisplay::None
    );

    let counts = summarize_harnesses(
        &[antigravity, pi_needs_auth, gemini_setup, claude_missing],
        &[],
    );
    assert_eq!(
        counts,
        HarnessSummaryCounts {
            ready: 1,
            detecting: 0,
            needs_attention: 2,
            not_installed: 1,
        }
    );
    assert_eq!(
        counts.format_summary(),
        "1 ready locally · 2 need setup or sign-in · 1 not installed"
    );
}

#[test]
fn settings_modal_dimensions_scale_responsively_within_bounds() {
    let (w_1080, h_1080) = settings_modal_dimensions(1920.0, 1080.0);
    assert_eq!((w_1080, h_1080), (1120.0, 907.0));

    let (w_small, h_small) = settings_modal_dimensions(800.0, 600.0);
    assert_eq!((w_small, h_small), (760.0, 560.0));

    let (w_4k, h_4k) = settings_modal_dimensions(2560.0, 1440.0);
    assert_eq!((w_4k, h_4k), (1120.0, 920.0));
}
