use sage_domain::harness::{HarnessBrand, ModelOption};
use sage_ui_model::{
    HarnessCatalogEntry, HarnessMark, IdentitySource, SageRunIdentityInput, SubagentOrigin,
    SubagentUiState, resolve_native_identity, resolve_sagerun_identity,
};

fn model(id: &str, name: &str) -> ModelOption {
    ModelOption {
        id: id.into(),
        name: name.into(),
        description: None,
        is_default: Some(false),
        context_window: None,
        effort_levels: None,
    }
}

#[test]
fn subagent_identity_and_state_resolution_contracts() {
    let claude_models = [model("claude-opus-5-5", "Claude Opus 5.5")];
    let codex_models = [model("gpt-6.3-astra", "GPT-6.3 Astra")];
    let agy_models = [model("gemini-4-neon", "Gemini 4 Neon")];
    let catalog = [
        HarnessCatalogEntry {
            harness_id: "claude-code",
            binding_id: Some("claude-code-sdk"),
            brand: Some(HarnessBrand::Claude),
            display_name: "Claude Code",
            models: &claude_models,
        },
        HarnessCatalogEntry {
            harness_id: "codex",
            binding_id: Some("codex"),
            brand: Some(HarnessBrand::Codex),
            display_name: "Codex",
            models: &codex_models,
        },
        HarnessCatalogEntry {
            harness_id: "antigravity",
            binding_id: Some("antigravity-acp"),
            brand: Some(HarnessBrand::Antigravity),
            display_name: "Antigravity",
            models: &agy_models,
        },
        HarnessCatalogEntry {
            harness_id: "custom-acp-1",
            binding_id: Some("custom-acp-1"),
            brand: None,
            display_name: "My Custom Agent",
            models: &[],
        },
    ];

    // 1. Native Claude with reported model -> Claude mark, catalog model name, Reported.
    let c = resolve_native_identity(
        Some("claude-code-sdk"),
        Some("claude-opus-5-5"),
        Some("high"),
        &catalog,
    );
    assert_eq!(c.mark, HarnessMark::Brand(HarnessBrand::Claude));
    assert_eq!(c.model_display_name.as_deref(), Some("Claude Opus 5.5"));
    assert_eq!(c.effort.as_deref(), Some("high"));
    assert_eq!(c.source, IdentitySource::Reported);
    assert_eq!(c.origin, SubagentOrigin::Native);
    assert!(c.tooltip().contains("Claude Code · Claude Opus 5.5"));

    // 2. Native Codex without reported model -> Codex mark, Inherited tooltip.
    let x = resolve_native_identity(Some("codex"), None, None, &catalog);
    assert_eq!(x.mark, HarnessMark::Brand(HarnessBrand::Codex));
    assert_eq!(x.model_display_name, None);
    assert_eq!(x.source, IdentitySource::Inherited);
    assert!(x.tooltip().contains("Model: same as parent (not reported)"));

    // 3. Sage-run child on Antigravity with model id in catalog -> Antigravity mark + display name.
    let a = resolve_sagerun_identity(
        SageRunIdentityInput {
            harness_id: Some("antigravity-acp"),
            brand: None,
            model_id: Some("gemini-4-neon"),
            model_display_name: None,
            effort: Some("xhigh"),
            identity_source: "session",
        },
        &catalog,
    );
    assert_eq!(a.mark, HarnessMark::Brand(HarnessBrand::Antigravity));
    assert_eq!(a.model_display_name.as_deref(), Some("Gemini 4 Neon"));
    assert_eq!(a.source, IdentitySource::Session);
    assert_eq!(a.origin, SubagentOrigin::SageRun);
    assert!(a.tooltip().contains("Antigravity · Gemini 4 Neon"));
    // TT1: lifecycle-aware tooltip never labels terminal/orphaned children "Live child session".
    assert!(
        a.tooltip_for_state(SubagentUiState::Running)
            .contains("Live child session")
    );
    for (st, want) in [
        (SubagentUiState::Completed, "Completed subagent"),
        (SubagentUiState::Failed, "Failed subagent"),
        (SubagentUiState::Cancelled, "Cancelled subagent"),
        (SubagentUiState::TimedOut, "Timed out subagent"),
        (SubagentUiState::Orphaned, "Orphaned subagent"),
    ] {
        let tip = a.tooltip_for_state(st);
        assert!(tip.contains(want), "state={st:?} tip={tip}");
        assert!(
            !tip.contains("Live child session"),
            "state={st:?} tip={tip}"
        );
    }

    // 4. Custom ACP binding -> Monogram (never Brand) with deterministic seed.
    let m1 = resolve_native_identity(Some("custom-acp-1"), None, None, &catalog);
    let m2 = resolve_native_identity(Some("custom-acp-1"), None, None, &catalog);
    assert_eq!(m1.mark, m2.mark);
    assert!(matches!(m1.mark, HarnessMark::Monogram { letter: 'M', .. }));

    // 5. Unknown native states render "Interrupted", never "Completed"; all 9 Sage-run states map cleanly.
    assert_eq!(
        SubagentUiState::from_native(Some("mystery_state"), None, None),
        SubagentUiState::Unknown
    );
    assert_eq!(SubagentUiState::Unknown.label(), "Interrupted");
    for (state, wait, want) in [
        ("queued", None, SubagentUiState::Queued),
        (
            "queued",
            Some("spawnApproval"),
            SubagentUiState::WaitingSpawnApproval,
        ),
        ("starting", None, SubagentUiState::Starting),
        ("running", None, SubagentUiState::Running),
        (
            "waiting",
            Some("approval"),
            SubagentUiState::WaitingApproval,
        ),
        ("waiting", Some("input"), SubagentUiState::WaitingInput),
        ("completed", None, SubagentUiState::Completed),
        ("failed", None, SubagentUiState::Failed),
        ("cancelled", None, SubagentUiState::Cancelled),
        ("timedOut", None, SubagentUiState::TimedOut),
        ("orphaned", None, SubagentUiState::Orphaned),
    ] {
        assert_eq!(SubagentUiState::from_sagerun(state, wait), want);
    }
}
