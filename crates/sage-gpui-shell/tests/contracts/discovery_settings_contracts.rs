use gpui::{
    AppContext as _, Context, Element as _, Hsla, IntoElement, ParentElement as _, Render, Rgba,
    Styled as _, TestAppContext, Window, accesskit, div,
};
use gpui_component::IconName;
use sage_domain::harness::{
    HarnessDefinition, HarnessSignIn, HarnessUnavailableReason, OfferedAuthKind, OfferedAuthMethod,
};
use sage_gpui_core::chips::filter_chip;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, sync_appearance_tokens};
use sage_gpui_core::ui::{MenuRow, action_button};
use sage_gpui_shell::settings::{
    HarnessAuthDisplay, SettingsView, classify_harness_auth, classify_harness_readiness,
    default_selector_harnesses, join_multiline_args, parse_multiline_args,
    resolve_displayed_default_harness_id, visible_harnesses_grouped,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs, UiAppearance};

fn harness(id: &str, install_state: &str) -> HarnessDefinition {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "description": "", "installState": install_state,
        "source": "curated", "transport": "acp", "accountModelDiscovery": false,
        "bindingId": (install_state == "available").then(|| format!("{id}-acp")),
        "accessModes": [], "versionChecking": false, "brand": "codex"
    }))
    .unwrap()
}

fn asks_to_sign_in(id: &str) -> HarnessDefinition {
    HarnessDefinition {
        sign_in: Some(HarnessSignIn {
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
        ..harness(id, "available")
    }
}

fn unavailable(id: &str, reason: HarnessUnavailableReason) -> HarnessDefinition {
    HarnessDefinition {
        unavailable_reason: Some(reason),
        ..harness(id, "unavailable")
    }
}

fn ids<'a>(harnesses: impl IntoIterator<Item = &'a HarnessDefinition>) -> Vec<&'a str> {
    harnesses.into_iter().map(|h| h.id.as_str()).collect()
}

#[test]
fn settings_offer_only_agents_that_can_run_and_name_the_others() {
    let custom = HarnessDefinition {
        source: "custom".into(),
        ..harness("my-agent", "available")
    };
    let agents = [
        harness("pi", "available"),
        harness("codex", "available"),
        asks_to_sign_in("antigravity"),
        custom,
        unavailable("claude-code", HarnessUnavailableReason::VersionTooOld),
        harness("opencode", "notInstalled"),
        unavailable("ghost", HarnessUnavailableReason::BindingMissing),
        unavailable("hermes", HarnessUnavailableReason::ObservationOnly),
    ];
    let (ready, needs_attention, not_installed, not_supported) = visible_harnesses_grouped(&agents);
    assert_eq!(ids(ready), ["codex", "my-agent", "pi"]);
    assert_eq!(ids(needs_attention), ["antigravity", "claude-code"]);
    assert_eq!(ids(not_installed), ["opencode"]);
    assert_eq!(ids(not_supported), ["hermes"]);
    let auth = classify_harness_auth(&agents[2], classify_harness_readiness(&agents[2]), None);
    assert_eq!(auth, HarnessAuthDisplay::NeedsSignIn);

    let disabled = ["codex".to_owned()];
    let offered = ids(default_selector_harnesses(&agents, &disabled));
    for hidden in ["codex", "opencode", "ghost", "hermes"] {
        assert!(!offered.contains(&hidden), "{hidden} in {offered:?}");
    }
    assert!(offered.contains(&"my-agent"), "{offered:?}");
    let default = |chosen| resolve_displayed_default_harness_id(&agents, &[], Some(chosen));
    assert_eq!(default("codex"), Some("codex"));
    assert!(default("opencode").is_some_and(|other| other != "opencode"));
}

#[test]
fn arguments_of_a_custom_agent_keep_their_spaces() {
    let args = ["--acp", r"--config=C:\Program Files\agent.json"].map(str::to_owned);
    let typed = format!("\n  {} \n\n", join_multiline_args(&args));
    assert_eq!(parse_multiline_args(&typed), args);
}

#[gpui::test]
fn resources_are_read_only_while_their_page_is_shown(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-settings");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));
    let mut reads = |is_open: bool, section| {
        state.update(vcx, |s, cx| {
            if is_open && !s.settings_page_open() {
                s.open_settings(cx);
            } else if !is_open && s.settings_page_open() {
                s.navigate_back(cx);
            }
        });
        view.update(vcx, |v, cx| v.select_section_for_test(section, cx));
        vcx.run_until_parked();
        view.read_with(vcx, |v, _| v.is_resources_auto_poll_active())
    };
    assert!(!reads(false, SettingsSection::Resources));
    assert!(!reads(true, SettingsSection::Appearance));
    assert!(reads(true, SettingsSection::Resources));
    assert!(!reads(true, SettingsSection::Harnesses));
    assert!(reads(true, SettingsSection::Resources));
    assert!(!reads(false, SettingsSection::Resources));
}

struct OneChip;

impl Render for OneChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chip = filter_chip(
            "chip",
            "Done",
            false,
            true,
            &SagePalette::dark(),
            |_, _, _| {},
        );
        div().flex().child(chip)
    }
}

#[gpui::test]
fn interface_font_size_changes_the_size_of_text(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (view, vcx) = cx.add_window_view(|_, _| OneChip);
    let widths = [12, 16, 14].map(|font_size| {
        sync_appearance_tokens(&UiAppearance {
            font_size,
            ..UiAppearance::default()
        });
        view.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
        vcx.debug_bounds("chip").unwrap().size.width
    });
    assert!(widths[0] < widths[2] && widths[2] < widths[1], "{widths:?}");
}

#[gpui::test]
fn a_disabled_agent_and_the_chat_display_are_kept_after_a_restart(cx: &mut TestAppContext) {
    let profile = TestTempDir::new("sage-settings");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let display = TranscriptDisplayPrefs {
        tool_turn_display: ToolTurnDisplay::Expanded,
        hide_thinking_blocks: true,
        ..Default::default()
    };
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.set_transcript_display(display, cx);
        s.set_harness_enabled("codex", false, cx).unwrap();
    });
    let reopened = WorkbenchState::new(runtime);
    assert_eq!(reopened.transcript_display, display);
    assert_eq!(reopened.disabled_harnesses, ["codex"]);
}

fn contrast(text: Hsla, background: Hsla) -> f32 {
    let luminance = |color: Hsla| {
        let color = Rgba::from(color);
        let linear = |channel: f32| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    let (text, background) = (luminance(text), luminance(background));
    (text.max(background) + 0.05) / (text.min(background) + 0.05)
}

#[test]
fn text_is_readable_in_every_theme() {
    for (theme, p) in [
        ("dark", SagePalette::linear_charcoal()),
        ("light", SagePalette::light()),
    ] {
        for (name, text) in [
            ("primary", p.text_primary),
            ("body", p.text_body),
            ("secondary", p.text_secondary),
            ("muted", p.text_muted),
        ] {
            let ratio = contrast(text, p.card);
            assert!(ratio >= 4.5, "{theme} {name}: {ratio}");
        }
    }
}

#[test]
fn a_greyed_out_button_or_menu_row_is_unavailable_to_a_screen_reader() {
    let palette = SagePalette::dark();
    for disabled in [false, true] {
        let save = action_button(
            "save",
            "Save",
            IconName::Check,
            disabled,
            palette,
            |_, _, _| {},
        );
        let row = || MenuRow::new("undo", "Undo").disabled(disabled);
        for element in [save, row().build(&palette), row().build_compact(&palette)] {
            let mut node = accesskit::Node::new(element.a11y_role().unwrap());
            element.write_a11y_info(&mut node);
            assert_eq!(node.is_disabled(), disabled, "{:?}", node.role());
        }
    }
}
