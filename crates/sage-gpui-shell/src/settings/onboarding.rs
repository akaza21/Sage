mod harnesses;
mod import;
mod launch;
mod welcome;

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{HarnessOverride, UiAppearance};

use super::add_harness_modal::{AddHarnessModal, AddHarnessTab, CloseModalCallback};
use super::nav::SettingsSection;
use super::rows::row_title;
use super::ui::{action_button, card_surface};
use super::voice::VoiceRuntimeStatus;
use sage_gpui_core::back_button::BackButton;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, sage_icon, ui_px};
use sage_gpui_core::ui::{first_click, outlined_button};

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Step {
    Welcome,
    Harnesses,
    Import,
    Launch,
}

const STEPS: [(Step, &str); 4] = [
    (Step::Welcome, "Welcome"),
    (Step::Harnesses, "Harnesses"),
    (Step::Import, "Import"),
    (Step::Launch, "Launch"),
];

pub(crate) struct OnboardingView {
    state: Entity<WorkbenchState>,
    focus: FocusHandle,
    step: Step,
    device_input: Entity<InputState>,
    ui_appearance: UiAppearance,
    harness_overrides: Vec<HarnessOverride>,
    add_harness_modal: Option<Entity<AddHarnessModal>>,
    theme_grid_cols: u16,
    voice_probe: Option<VoiceRuntimeStatus>,
    last_voice_status_rev: u64,
    voice_task: Option<Task<()>>,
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
            harness_overrides: Vec::new(),
            add_harness_modal: None,
            theme_grid_cols: 3,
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
        self.add_harness_modal = None;
        let state = self.state.read(cx);
        self.ui_appearance = state.runtime.settings().ui_appearance().unwrap_or_default();
        self.harness_overrides = state.runtime.harness_overrides();
        let name = state.local_device_name().to_owned();
        self.device_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        cx.notify();
    }

    pub(super) fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        if step == Step::Import {
            self.state
                .update(cx, |state, cx| state.ensure_import_scan_loaded(cx));
        } else if step == Step::Launch && self.voice_probe.is_none() {
            self.probe_voice(cx);
        }
        cx.notify();
    }

    pub(super) fn open_add_harness_modal(
        &mut self,
        tab: AddHarnessTab,
        initial_harness_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.weak_entity();
        let on_close: CloseModalCallback = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.add_harness_modal = None;
                this.harness_overrides = this.state.read(cx).runtime.harness_overrides();
                cx.notify();
            });
        });
        self.add_harness_modal = Some(cx.new(|cx| {
            AddHarnessModal::new(
                self.state.clone(),
                tab,
                initial_harness_id,
                on_close,
                window,
                cx,
            )
        }));
        cx.notify();
    }

    fn leave_for(&self, section: SettingsSection, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.complete_onboarding(cx);
            state.open_settings_section(section, cx);
        });
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let typed = self.device_input.read(cx).value().trim().to_owned();
        self.state.update(cx, |state, cx| {
            if !typed.is_empty() && typed != state.local_device_name() {
                state.rename_local_device(Some(&typed), cx);
            }
            state.complete_onboarding(cx);
        });
    }

    fn render_step_pill(
        &self,
        (step, label): (Step, &'static str),
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = step == self.step;
        let done = step < self.step;
        let number = step as usize + 1;
        let (dot, on_dot) = match (done, active) {
            (true, _) => (palette.success, palette.text_inverse),
            (_, true) => (palette.accent, palette.text_inverse),
            _ => (palette.row_selected, palette.text_muted),
        };
        let mark = if done {
            Icon::new(IconName::Check).size(px(10.0)).into_any_element()
        } else {
            number.to_string().into_any_element()
        };
        h_flex()
            .id(("onboard-step", number))
            .debug_selector(move || format!("onboard-step-{number}"))
            .h(px(26.0))
            .px(px(9.0))
            .gap(px(6.0))
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .map(|pill| match active {
                true => pill
                    .bg(palette.row_selected)
                    .border_color(palette.hairline_strong)
                    .text_color(palette.text_primary)
                    .font_medium(),
                false => pill
                    .bg(card_surface(palette))
                    .border_color(palette.hairline)
                    .text_color(if done {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    })
                    .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary)),
            })
            .on_click(cx.listener(move |this, _, _, cx| this.set_step(step, cx)))
            .child(
                h_flex()
                    .size(px(15.0))
                    .rounded_full()
                    .bg(dot)
                    .justify_center()
                    .text_size(ui_px(10.0))
                    .font_semibold()
                    .text_color(on_dot)
                    .child(mark),
            )
            .child(div().text_size(ui_px(12.0)).child(label))
    }

    fn render_header(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let pills = STEPS.map(|step| self.render_step_pill(step, palette, cx));
        h_flex()
            .w_full()
            .flex_wrap()
            .min_h(px(54.0))
            .px(px(20.0))
            .py(px(10.0))
            .justify_between()
            .gap_2()
            .bg(palette.window)
            .rounded_t(px(13.0))
            .border_b_1()
            .border_color(palette.hairline)
            .child(h_flex().gap_2().child(sage_icon(18.0)).child(headline(
                13.5,
                "Welcome to Sage",
                palette,
            )))
            .child(h_flex().gap(px(6.0)).children(pills))
            .child(
                outlined_button("onboard-skip", "Skip", &palette)
                    .h(px(28.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.complete_onboarding(cx));
                    })),
            )
    }

    fn render_footer(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let at = self.step as usize;
        let previous = at.checked_sub(1).map(|index| STEPS[index].0);
        let next = STEPS.get(at + 1).map(|(step, _)| *step);
        let left = match previous {
            Some(step) => BackButton::new("onboard-back", "Back", palette)
                .on_click(cx.listener(move |this, _, _, cx| this.set_step(step, cx)))
                .into_any_element(),
            None => action_button(
                "onboard-open-settings",
                "Settings…",
                IconName::Settings,
                false,
                palette,
                cx.listener(|this, _, _, cx| this.leave_for(SettingsSection::Appearance, cx)),
            )
            .into_any_element(),
        };
        let (id, label, icon) = match next {
            Some(_) => ("onboard-next", "Continue", IconName::ArrowRight),
            None => ("onboard-start", "Start using Sage", IconName::Check),
        };
        let right = Button::new(id)
            .debug_selector(move || id.to_owned())
            .primary()
            .small()
            .h(px(28.0))
            .icon(icon)
            .label(label)
            .on_click(first_click(cx.listener(move |this, _, _, cx| match next {
                Some(step) => this.set_step(step, cx),
                None => this.finish(cx),
            })));
        h_flex()
            .px(px(20.0))
            .py(px(12.0))
            .justify_between()
            .bg(palette.window)
            .rounded_b(px(13.0))
            .border_t_1()
            .border_color(palette.hairline)
            .child(left)
            .child(right)
    }
}

fn headline(size: f32, text: &'static str, palette: SagePalette) -> Div {
    row_title(text, palette)
        .text_size(ui_px(size))
        .font_semibold()
}

fn icon_title(icon: impl Into<Icon>, text: &'static str, palette: SagePalette) -> Div {
    let icon = icon.into().size(px(15.0)).text_color(palette.text_muted);
    h_flex()
        .gap(px(8.0))
        .child(icon)
        .child(row_title(text, palette))
}

impl Render for OnboardingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let step = match self.step {
            Step::Welcome => self.render_welcome(palette, cx),
            Step::Harnesses => self.render_harnesses(palette, cx),
            Step::Import => self.render_import(palette, cx),
            Step::Launch => self.render_launch(palette, cx),
        };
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
            .children(self.add_harness_modal.clone())
            .focus_trap("onboarding-focus", &self.focus)
    }
}
