//! 3-step Welcome & Initial Setup wizard in calm Linear visual grammar:
//! Step 1 (Welcome & Theme), Step 2 (Harnesses), Step 3 (Workspace, Voice & Launch).

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, px,
    relative,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, v_flex};
use sage_voice::{VoicePaths, current_ort_runtime_spec, total_disk_bytes};
use sage_workbench_store::UiAppearance;

use super::onboarding_cards::{
    OnboardingVoiceProbe, render_capability_grid, render_harness_row, render_voice_launch_card,
    render_welcome_hero,
};
use crate::settings::onboarding_chrome::{render_onboarding_footer, render_onboarding_header};
use crate::settings::onboarding_theme_card::{
    render_device_card, render_harnesses_step_header, render_theme_preview_card,
    render_workspace_card, sort_onboarding_harnesses,
};
use crate::settings::{CuratedTheme, OnboardingStep, is_harness_visible_in_settings};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{SagePalette, apply_sage_theme_preset, sync_appearance_tokens};
use crate::ui::toast;

pub(super) struct OnboardingView {
    state: Entity<WorkbenchState>,
    step: OnboardingStep,
    device_input: Entity<InputState>,
    ui_appearance: UiAppearance,
    theme_grid_cols: u16,
    voice_probe: Option<OnboardingVoiceProbe>,
    voice_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl OnboardingView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (detected, ui_appearance) = {
            let s = state.read(cx);
            (
                s.local_device_name().to_owned(),
                s.runtime.settings().ui_appearance().unwrap_or_default(),
            )
        };
        let device_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Local device name");
            input.set_value(detected, window, cx);
            input
        });
        let input_sub = cx.subscribe_in(&device_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            step: OnboardingStep::Welcome,
            device_input,
            ui_appearance,
            theme_grid_cols: 3,
            voice_probe: None,
            voice_task: None,
            _subscriptions: vec![input_sub, state_sub],
        }
    }

    pub(super) fn reset_to_step_zero(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = OnboardingStep::Welcome;
        self.voice_probe = None;
        self.voice_task = None;
        let (current_name, appearance) = {
            let s = self.state.read(cx);
            (
                s.local_device_name().to_owned(),
                s.runtime.settings().ui_appearance().unwrap_or_default(),
            )
        };
        self.ui_appearance = appearance;
        self.device_input
            .update(cx, |inp, cx| inp.set_value(current_name, window, cx));
        cx.notify();
    }

    fn set_step(&mut self, next: OnboardingStep, cx: &mut Context<Self>) {
        self.step = next;
        if next == OnboardingStep::Launch && self.voice_probe.is_none() {
            self.probe_voice_async(cx);
        }
        cx.notify();
    }

    fn probe_voice_async(&mut self, cx: &mut Context<Self>) {
        let profile_dir = self.state.read(cx).runtime.profile_dir().to_path_buf();
        self.voice_task = Some(cx.spawn(async move |this, cx| {
            let probe = cx
                .background_executor()
                .spawn(async move {
                    let ort = current_ort_runtime_spec();
                    let paths = VoicePaths::new(profile_dir.join("voice"));
                    let ready = ort.is_some_and(|spec| paths.is_ready_fast(spec));
                    OnboardingVoiceProbe {
                        supported: ort.is_some(),
                        ready,
                        expected_bytes: total_disk_bytes(ort),
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.voice_probe = Some(probe);
                view.voice_task = None;
                cx.notify();
            });
        }));
    }

    fn apply_curated_theme(
        &mut self,
        curated: CuratedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let mut next = runtime
            .settings()
            .ui_appearance()
            .unwrap_or_else(|_| self.ui_appearance.clone());
        next.theme = curated.ui_theme;
        next.dark_theme.preset = curated.dark_preset.as_preset_str().to_owned();
        next.dark_theme.accent = curated.dark_accent_hex.to_owned();
        next.light_theme.accent = curated.light_accent_hex.to_owned();
        if let Ok(saved) = runtime.settings().set_ui_appearance(next) {
            sync_appearance_tokens(&saved);
            self.ui_appearance = saved;
            self.state.update(cx, |s, cx| {
                s.theme = curated.ui_theme;
                s.dark_preset = curated.dark_preset;
                apply_sage_theme_preset(curated.ui_theme, curated.dark_preset, Some(window), cx);
                cx.notify();
            });
            cx.notify();
        }
    }

    fn toggle_harness_enabled(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let next_enabled = !self.ui_appearance.is_harness_enabled(&harness_id);
        if let Ok(disabled) = self.state.update(cx, |s, cx| {
            s.set_harness_enabled(&harness_id, next_enabled, cx)
        }) {
            self.ui_appearance.disabled_harnesses = disabled;
            cx.notify();
        }
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let typed = self.device_input.read(cx).value().trim().to_owned();
        let current = self.state.read(cx).local_device_name().to_owned();
        self.state.update(cx, |s, cx| {
            if !typed.is_empty() && typed != current {
                let _ = s.rename_local_device(Some(&typed), cx);
            }
            s.complete_onboarding(cx);
        });
    }

    fn render_step_welcome(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let (active_theme, dark_preset) = {
            let s = self.state.read(cx);
            (s.theme, s.dark_preset)
        };
        let view_cols = cx.entity().downgrade();
        let view_theme = cx.entity().downgrade();

        v_flex()
            .gap(px(18.0))
            .child(render_welcome_hero(palette))
            .child(render_capability_grid(palette))
            .child(render_theme_preview_card(
                active_theme,
                dark_preset,
                &self.ui_appearance.dark_theme.accent,
                self.theme_grid_cols,
                palette,
                move |next_cols, cx| {
                    let _ = view_cols.update(cx, |this, cx| {
                        if this.theme_grid_cols != next_cols {
                            this.theme_grid_cols = next_cols;
                            cx.notify();
                        }
                    });
                },
                move |curated, win, cx| {
                    let _ = view_theme.update(cx, |this, cx| {
                        this.apply_curated_theme(curated, win, cx);
                    });
                },
            ))
            .into_any_element()
    }

    fn render_step_harnesses(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let (harnesses_raw, selected_id) = {
            let s = self.state.read(cx);
            (s.harnesses.clone(), s.selected_harness_id.clone())
        };
        let mut harnesses: Vec<_> = harnesses_raw
            .into_iter()
            .filter(is_harness_visible_in_settings)
            .collect();
        sort_onboarding_harnesses(&mut harnesses);
        let ready_count = harnesses
            .iter()
            .filter(|h| h.install_state == "available")
            .count();

        let card_bg = if palette.is_dark {
            palette.raised
        } else {
            palette.subcard
        };
        let mut list_card = v_flex()
            .id("onboard-harness-list")
            .max_h(px(340.0))
            .rounded(px(10.0))
            .bg(card_bg)
            .border_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .overflow_y_scrollbar();

        for (idx, h) in harnesses.iter().enumerate() {
            if idx > 0 {
                list_card = list_card.child(div().h(px(1.0)).w_full().bg(palette.hairline));
            }
            let is_default = selected_id.as_deref() == Some(h.id.as_str());
            let enabled = self.ui_appearance.is_harness_enabled(&h.id);
            let toggle_id = h.id.clone();
            list_card = list_card.child(render_harness_row(
                h,
                enabled,
                is_default,
                palette,
                &mono,
                &self.state,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_harness_enabled(toggle_id.clone(), cx);
                }),
            ));
        }

        v_flex()
            .gap(px(14.0))
            .child(render_harnesses_step_header(
                ready_count,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.complete_onboarding(cx);
                        s.open_settings_section(SettingsSection::Harnesses, cx);
                    });
                }),
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.start_harness_refresh_with_toast("Checking harnesses…", cx);
                    });
                }),
            ))
            .child(list_card)
            .into_any_element()
    }

    fn render_step_launch(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let (detected_os, projects_count, voice_ui) = {
            let s = self.state.read(cx);
            (
                s.device_prefs.detected_os_name.clone(),
                s.projects.len(),
                s.voice_state.clone(),
            )
        };
        v_flex()
            .gap(px(14.0))
            .child(render_voice_launch_card(
                self.voice_probe,
                &voice_ui,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.voice_state.error = None;
                        if let Err(err) = s.runtime.start_voice_download() {
                            s.push_toast(err, true);
                        } else {
                            s.voice_state.downloading = true;
                        }
                        cx.notify();
                    });
                }),
                cx.listener(|this, _, _, cx| {
                    this.state.read(cx).runtime.cancel_voice_download();
                    toast(&this.state, "Cancelling voice model download…", false, cx);
                }),
            ))
            .child(render_device_card(
                &self.device_input,
                &detected_os,
                palette,
                cx.listener(|this, _, window, cx| {
                    let detected = this.state.update(cx, |s, cx| {
                        let _ = s.rename_local_device(None, cx);
                        s.local_device_name().to_owned()
                    });
                    this.device_input
                        .update(cx, |inp, cx| inp.set_value(detected, window, cx));
                }),
            ))
            .child(render_workspace_card(
                projects_count,
                palette,
                cx.listener(|this, _, _, cx| {
                    crate::state::prompt_open_project_folder(this.state.clone(), cx);
                }),
            ))
            .into_any_element()
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let current = self.step;
        let view_step = cx.entity().downgrade();
        let header = render_onboarding_header(
            current,
            palette,
            move |step, _, cx| {
                let _ = view_step.update(cx, |this, cx| this.set_step(step, cx));
            },
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.complete_onboarding(cx));
            }),
        );
        let footer = render_onboarding_footer(
            current,
            palette,
            cx.listener(move |this, _, _, cx| {
                if let Some(prev) = current.prev() {
                    this.set_step(prev, cx);
                } else {
                    this.state.update(cx, |s, cx| {
                        s.complete_onboarding(cx);
                        s.open_settings_section(SettingsSection::Appearance, cx);
                    });
                }
            }),
            cx.listener(move |this, _, _, cx| {
                if let Some(next) = current.next() {
                    this.set_step(next, cx);
                } else {
                    this.finish(cx);
                }
            }),
        );

        v_flex()
            .w(px(700.0))
            .max_w(relative(0.94))
            .max_h(relative(0.88))
            .rounded(px(14.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                v_flex().flex_1().min_h_0().py(px(6.0)).pr(px(4.0)).child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(22.0))
                        .py(px(16.0))
                        .child(match current {
                            OnboardingStep::Welcome => self.render_step_welcome(palette, cx),
                            OnboardingStep::Harnesses => self.render_step_harnesses(palette, cx),
                            OnboardingStep::Launch => self.render_step_launch(palette, cx),
                        }),
                ),
            )
            .child(footer)
    }
}
