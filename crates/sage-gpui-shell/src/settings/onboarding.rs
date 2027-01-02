mod chrome;
mod harnesses;
mod launch;
mod welcome;

use gpui::{
    AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Task, Window, px, relative,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{NewChatDefaults, UiAppearance, VoicePreferences};

use super::harness_readiness::resolve_displayed_default_harness_id;
use super::nav::SettingsSection;
use super::rows::row_title;
use super::voice::VoiceRuntimeStatus;
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Step {
    Welcome,
    Harnesses,
    Launch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingMenu {
    Model,
    Effort,
}

pub(super) const STEPS: [(Step, &str); 3] = [
    (Step::Welcome, "Welcome"),
    (Step::Harnesses, "Harnesses"),
    (Step::Launch, "Launch"),
];

pub(crate) struct OnboardingView {
    pub(super) state: Entity<WorkbenchState>,
    focus: FocusHandle,
    pub(super) step: Step,
    pub(super) device_input: Entity<InputState>,
    pub(super) ui_appearance: UiAppearance,
    pub(super) theme_grid_cols: u16,
    pub(super) configured_default_harness_id: Option<String>,
    pub(super) configured_default_model_id: Option<String>,
    pub(super) configured_default_effort: Option<String>,
    pub(super) harness_models: Vec<ModelOption>,
    pub(super) harness_models_for: Option<String>,
    pub(super) harness_models_loading: bool,
    models_seq: u64,
    models_task: Option<Task<()>>,
    pub(super) default_panel_bounds: BoundsCell,
    pub(super) review_path_harness_id: Option<String>,
    pub(super) other_agents_expanded: bool,
    pub(super) open_menu: Option<(OnboardingMenu, PopoverAnchor)>,
    pub(super) voice_prefs: VoicePreferences,
    pub(super) voice_probe: Option<VoiceRuntimeStatus>,
    last_voice_status_rev: u64,
    pub(super) voice_task: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl OnboardingView {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let device_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name of this device"));
        let typed = cx.subscribe(&device_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let state_changed = cx.observe(&state, |view, state, cx| {
            let voice_rev = state.read(cx).voice_state.status_rev;
            if std::mem::replace(&mut view.last_voice_status_rev, voice_rev) != voice_rev
                && view.voice_probe.is_some()
            {
                view.probe_voice(cx);
            }
            cx.notify();
        });
        let last_voice_status_rev = state.read(cx).voice_state.status_rev;
        let mut view = Self {
            state,
            focus,
            step: Step::Welcome,
            device_input,
            ui_appearance: UiAppearance::default(),
            theme_grid_cols: 3,
            configured_default_harness_id: None,
            configured_default_model_id: None,
            configured_default_effort: None,
            harness_models: Vec::new(),
            harness_models_for: None,
            harness_models_loading: false,
            models_seq: 0,
            models_task: None,
            default_panel_bounds: BoundsCell::default(),
            review_path_harness_id: None,
            other_agents_expanded: false,
            open_menu: None,
            voice_prefs: VoicePreferences::default(),
            voice_probe: None,
            last_voice_status_rev,
            voice_task: None,
            _subscriptions: [typed, state_changed],
        };
        view.start_over(window, cx);
        view
    }

    pub(crate) fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Welcome;
        self.voice_probe = None;
        self.voice_task = None;
        self.open_menu = None;
        self.review_path_harness_id = None;
        self.other_agents_expanded = false;
        let state = self.state.read(cx);
        let settings = state.runtime.settings();
        self.ui_appearance = settings.ui_appearance().unwrap_or_default();
        self.voice_prefs = settings.voice_preferences().unwrap_or_default();
        let defaults = settings.new_chat_defaults().unwrap_or_default();
        self.configured_default_harness_id = defaults.harness_id;
        self.configured_default_model_id = defaults.model_id;
        self.configured_default_effort = defaults.effort;
        let name = state.local_device_name().to_owned();
        self.device_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        cx.notify();
    }

    pub(super) fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.open_menu = None;
        if step == Step::Harnesses {
            self.refresh_default_models(cx);
        }
        if step == Step::Launch && self.voice_probe.is_none() {
            self.probe_voice(cx);
        }
        cx.notify();
    }

    pub(super) fn default_harness_id<'a>(
        &self,
        harnesses: &'a [HarnessDefinition],
    ) -> Option<&'a str> {
        resolve_displayed_default_harness_id(
            harnesses,
            &self.ui_appearance.disabled_harnesses,
            self.configured_default_harness_id.as_deref(),
        )
    }

    pub(super) fn refresh_default_models(&mut self, cx: &mut Context<Self>) {
        let target = {
            let harnesses = &self.state.read(cx).harnesses;
            self.default_harness_id(harnesses).map(str::to_owned)
        };
        if target.is_none()
            || (self.harness_models_for == target && !self.harness_models.is_empty())
        {
            return;
        }
        let Some(harness_id) = target else {
            return;
        };
        self.models_seq = self.models_seq.wrapping_add(1);
        let seq = self.models_seq;
        self.harness_models_for = Some(harness_id.clone());
        self.harness_models_loading = true;
        let runtime = self.state.read(cx).runtime.clone();
        let asked = harness_id.clone();
        let task = cx.background_spawn(async move { runtime.models_for_harness(&asked) });
        self.models_task = Some(cx.spawn(async move |this, cx| {
            let models = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.models_seq != seq {
                    return;
                }
                this.harness_models = models;
                this.harness_models_loading = false;
                cx.notify();
            });
        }));
    }

    pub(super) fn save_defaults(&mut self, defaults: NewChatDefaults, cx: &mut Context<Self>) {
        let saved = self.state.update(cx, |state, cx| {
            state.change_new_chat_defaults(defaults.clone(), cx)
        });
        match saved {
            Ok(()) => {
                self.configured_default_harness_id = defaults.harness_id;
                self.configured_default_model_id = defaults.model_id;
                self.configured_default_effort = defaults.effort;
            }
            Err(err) => {
                self.state.update(cx, |state, _| {
                    state.push_toast(format!("Could not save default harness: {err}"), true);
                });
            }
        }
        cx.notify();
    }

    pub(super) fn leave_for(&self, section: SettingsSection, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.complete_onboarding(cx);
            state.open_settings_section(section, cx);
        });
    }

    pub(super) fn finish(&mut self, cx: &mut Context<Self>) {
        let typed = self.device_input.read(cx).value().trim().to_owned();
        self.state.update(cx, |state, cx| {
            if !typed.is_empty() && typed != state.local_device_name() {
                state.rename_local_device(Some(&typed), cx);
            }
            state.complete_onboarding(cx);
        });
    }

    pub(super) fn choose_harness_binary(
        &mut self,
        harness_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select harness executable".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.first()
            {
                let chosen = path.display().to_string();
                let _ = view.update(cx, |this, cx| {
                    let rt = this.state.read(cx).runtime.clone();
                    let saved_cfg = rt.settings().harness_overrides().ok().and_then(|list| {
                        list.into_iter()
                            .find(|o| o.harness_id == harness_id)
                            .and_then(|o| o.config_dir)
                    });
                    match rt.save_harness_override(&harness_id, Some(&chosen), saved_cfg.as_deref())
                    {
                        Ok(_) => sage_gpui_core::ui::toast(
                            &this.state,
                            "Saved binary path; re-checking…",
                            false,
                            cx,
                        ),
                        Err(err) => sage_gpui_core::ui::toast(
                            &this.state,
                            format!("Could not save path: {err}"),
                            true,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn set_enabled(&mut self, harness_id: &str, enabled: bool, cx: &mut Context<Self>) {
        let disabled = self.state.update(cx, |state, cx| {
            state.set_harness_enabled(harness_id, enabled, cx)
        });
        if let Ok(disabled) = disabled {
            self.ui_appearance.disabled_harnesses = disabled;
            cx.notify();
        }
    }
}

pub(super) fn headline(size: f32, text: &'static str, palette: SagePalette) -> Div {
    row_title(text, palette)
        .text_size(ui_px(size))
        .font_semibold()
}

pub(super) fn icon_title(icon: impl Into<Icon>, text: &'static str, palette: SagePalette) -> Div {
    let icon = icon.into().size(px(15.0)).text_color(palette.text_muted);
    h_flex()
        .gap(px(8.0))
        .child(icon)
        .child(row_title(text, palette))
}

impl Render for OnboardingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let step = match self.step {
            Step::Welcome => self.render_welcome(palette, cx),
            Step::Harnesses => self.render_harnesses(palette, cx),
            Step::Launch => self.render_launch(palette, cx),
        };
        let menu = self.render_open_menu(palette, window, cx);
        v_flex()
            .relative()
            .w(px(740.0))
            .max_w(relative(0.94))
            .max_h(relative(0.88))
            .rounded(px(14.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_header(palette, cx))
            .child(
                v_flex().flex_1().min_h_0().py(px(6.0)).pr(px(4.0)).child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(22.0))
                        .py(px(16.0))
                        .child(step),
                ),
            )
            .child(self.render_footer(palette, cx))
            .children(menu)
            .focus_trap("onboarding-focus", &self.focus)
    }
}
