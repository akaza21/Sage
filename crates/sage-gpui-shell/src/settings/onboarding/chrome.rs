//! Header, step pills, footer, and inline Model/Thinking dropdown overlays for `OnboardingView`.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use sage_domain::harness::ModelOption;
use sage_workbench_store::NewChatDefaults;

use super::{OnboardingMenu, OnboardingView, STEPS, Step, headline};
use crate::settings::nav::SettingsSection;
use crate::settings::ui::{action_button, card_surface};
use sage_gpui_chat::agent::cap_effort;
use sage_gpui_core::back_button::BackButton;
use sage_gpui_core::popover::closing;
use sage_gpui_core::theme::{SagePalette, sage_icon, ui_px};
use sage_gpui_core::ui::{ContextMenu, ContextMenuItem, first_click, outlined_button};

impl OnboardingView {
    pub(super) fn render_open_menu(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (kind, anchor) = self.open_menu?;
        let entity = cx.entity();
        let (id, width, items) = match kind {
            OnboardingMenu::Model => {
                let active = ModelOption::launched(
                    &self.harness_models,
                    self.configured_default_model_id.as_deref(),
                )
                .map(|m| m.id.as_str());
                let items: Vec<_> = self
                    .harness_models
                    .iter()
                    .take(60)
                    .map(|m| {
                        let mid = m.id.clone();
                        let target = entity.clone();
                        ContextMenuItem::new(
                            format!("ob-model-{}", m.id),
                            m.name.clone(),
                            move |_, cx| {
                                target.update(cx, |this, cx| {
                                    let hid = this
                                        .default_harness_id(&this.state.read(cx).harnesses)
                                        .map(str::to_owned);
                                    let effort = this.configured_default_effort.clone();
                                    this.save_defaults(
                                        NewChatDefaults {
                                            harness_id: hid,
                                            model_id: Some(mid.clone()),
                                            effort,
                                        },
                                        cx,
                                    );
                                });
                            },
                        )
                        .checked(active == Some(m.id.as_str()))
                    })
                    .collect();
                ("onboard-model-menu", 240.0, items)
            }
            OnboardingMenu::Effort => {
                let launched = ModelOption::launched(
                    &self.harness_models,
                    self.configured_default_model_id.as_deref(),
                );
                let levels = launched
                    .and_then(|m| m.effort_levels.as_ref())
                    .filter(|v| !v.is_empty())?;
                let cur = self.configured_default_effort.as_deref();
                let target_def = entity.clone();
                let mut items = vec![
                    ContextMenuItem::new("ob-effort-default", "Default", move |_, cx| {
                        target_def.update(cx, |this, cx| {
                            let hid = this
                                .default_harness_id(&this.state.read(cx).harnesses)
                                .map(str::to_owned);
                            let mid = this.configured_default_model_id.clone();
                            this.save_defaults(
                                NewChatDefaults {
                                    harness_id: hid,
                                    model_id: mid,
                                    effort: None,
                                },
                                cx,
                            );
                        });
                    })
                    .checked(cur.is_none()),
                ];
                for level in levels {
                    let lv = level.clone();
                    let target = entity.clone();
                    items.push(
                        ContextMenuItem::new(
                            format!("ob-effort-{level}"),
                            cap_effort(level),
                            move |_, cx| {
                                target.update(cx, |this, cx| {
                                    let hid = this
                                        .default_harness_id(&this.state.read(cx).harnesses)
                                        .map(str::to_owned);
                                    let mid = this.configured_default_model_id.clone();
                                    this.save_defaults(
                                        NewChatDefaults {
                                            harness_id: hid,
                                            model_id: mid,
                                            effort: Some(lv.clone()),
                                        },
                                        cx,
                                    );
                                });
                            },
                        )
                        .checked(cur == Some(level.as_str())),
                    );
                }
                ("onboard-effort-menu", 180.0, items)
            }
        };
        if items.is_empty() {
            return None;
        }
        let close = closing(&entity, |this| this.open_menu.take().is_some());
        Some(
            ContextMenu::new(id, anchor, vec![items])
                .width(width)
                .render(palette, window, close, cx),
        )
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
            .h(px(26.0))
            .px(px(9.0))
            .gap(px(6.0))
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .map(|pill| match active {
                true => pill
                    .bg(palette.row_selected)
                    .border_color(palette.accent)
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

    pub(super) fn render_header(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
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

    pub(super) fn render_footer(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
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
