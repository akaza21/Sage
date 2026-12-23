//! One option: its name, what it does, its control and the gear with Reset and Copy.

use gpui::{
    AnyElement, ClickEvent, Context, Entity, Role, SharedString, accesskit::Toggled, div,
    prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{EditorSettings, EditorValue};

use super::editor_options::{EditorOptions, OpenMenu};
use crate::theme::SagePalette;
use crate::ui::{ContextMenuItem, check_mark, copy_and_toast, ghost_icon_button};

const CONTROL_WIDTH_PX: f32 = 200.0;

pub(super) enum OptionControl {
    Toggle,
    Number(&'static [(i64, &'static str)]),
    Choice(&'static [(&'static str, &'static str)]),
    Patterns,
}

pub(super) struct EditorOption {
    pub(super) key: &'static str,
    pub(super) title: &'static str,
    pub(super) detail: &'static str,
    pub(super) control: OptionControl,
}

impl EditorOption {
    pub(super) fn is_modified(&self, settings: &EditorSettings, defaults: &EditorSettings) -> bool {
        settings.get(self.key) != defaults.get(self.key)
    }

    pub(super) fn matches(&self, group: &str, words: &str) -> bool {
        let text = [self.key, group, self.title, self.detail]
            .join(" ")
            .to_lowercase();
        words.split_whitespace().all(|word| text.contains(word))
    }

    fn choices(&self) -> Vec<(serde_json::Value, &'static str)> {
        match self.control {
            OptionControl::Number(choices) => choices
                .iter()
                .map(|(value, label)| ((*value).into(), *label))
                .collect(),
            OptionControl::Choice(choices) => choices
                .iter()
                .map(|(value, label)| ((*value).into(), *label))
                .collect(),
            OptionControl::Toggle | OptionControl::Patterns => Vec::new(),
        }
    }

    pub(super) fn choice_menu(
        &'static self,
        options: &Entity<EditorOptions>,
        value: &serde_json::Value,
    ) -> Vec<Vec<ContextMenuItem>> {
        let items = self.choices().into_iter().map(|(choice, label)| {
            let options = options.clone();
            let is_chosen = choice == *value;
            ContextMenuItem::new(label, label, move |_, cx| {
                options.update(cx, |options, cx| options.save(self.key, choice.clone(), cx));
            })
            .keys(if is_chosen { "✓" } else { "" })
        });
        vec![items.collect()]
    }

    pub(super) fn more_menu(
        &'static self,
        options: &Entity<EditorOptions>,
        value: &serde_json::Value,
        default: Option<serde_json::Value>,
    ) -> Vec<Vec<ContextMenuItem>> {
        let is_modified = default.as_ref().is_some_and(|default| default != value);
        let resets = options.clone();
        let copy = |id, label, text: String, told: &'static str| {
            let options = options.clone();
            ContextMenuItem::new(id, label, move |_, cx| {
                let state = options.read(cx).state.clone();
                copy_and_toast(&state, text.clone(), told, cx);
            })
        };
        vec![
            vec![
                ContextMenuItem::new("option-reset", "Reset Setting", move |_, cx| {
                    let default = default.clone().unwrap_or_default();
                    resets.update(cx, |options, cx| options.save(self.key, default, cx));
                })
                .only_if(is_modified),
            ],
            vec![
                copy(
                    "option-copy-id",
                    "Copy Setting ID",
                    self.key.to_owned(),
                    "Copied the setting ID",
                ),
                copy(
                    "option-copy-json",
                    "Copy Setting as JSON",
                    format!("\"{}\": {value}", self.key),
                    "Copied the setting",
                ),
            ],
        ]
    }

    pub(super) fn render(
        &'static self,
        group: &'static str,
        value: &EditorValue,
        is_modified: bool,
        patterns: &Entity<InputState>,
        palette: SagePalette,
        cx: &mut Context<EditorOptions>,
    ) -> AnyElement {
        let key = self.key;
        let hover_group = SharedString::from(format!("option-{key}"));
        let title = h_flex()
            .flex_wrap()
            .text_size(px(13.0))
            .line_height(px(18.0))
            .child(
                div()
                    .text_color(palette.text_secondary)
                    .font_medium()
                    .child(format!("{group}:\u{a0}")),
            )
            .child(div().font_semibold().child(self.title))
            .when(is_modified, |title| {
                title.child(
                    div()
                        .text_size(px(11.0))
                        .italic()
                        .text_color(palette.text_muted)
                        .child("\u{a0}(Modified)"),
                )
            });
        let detail = div()
            .text_size(px(12.5))
            .line_height(px(18.0))
            .text_color(palette.text_secondary)
            .child(self.detail);
        let row = v_flex()
            .group(hover_group.clone())
            .debug_selector(move || format!("option-{key}-{is_modified}"))
            .relative()
            .w_full()
            .max_w(px(900.0))
            .pl(px(16.0))
            .pr(px(14.0))
            .pt(px(11.0))
            .pb(px(13.0))
            .rounded(px(6.0))
            .hover(move |row| row.bg(palette.fill_soft))
            .when(is_modified, |row| {
                row.child(
                    div()
                        .absolute()
                        .left(px(4.0))
                        .top(px(13.0))
                        .bottom(px(14.0))
                        .w(px(3.0))
                        .rounded(px(2.0))
                        .bg(palette.accent),
                )
            })
            .child(title);
        let more = div().absolute().right(px(8.0)).top(px(8.0)).child(
            ghost_icon_button(
                SharedString::from(format!("{key}-more")),
                IconName::Settings,
                "More Actions",
            )
            .opacity(0.0)
            .group_hover(hover_group, |more| more.opacity(1.0))
            .focus_visible(|more| more.opacity(1.0))
            .on_click(cx.listener(move |options, event: &ClickEvent, _, cx| {
                options.open_menu(OpenMenu::More(self), event.position(), cx);
            })),
        );
        match &self.control {
            OptionControl::Toggle => {
                let on = *value == EditorValue::Bool(true);
                row.child(
                    h_flex()
                        .id(key)
                        .debug_selector(move || format!("option-toggle-{key}"))
                        .role(Role::CheckBox)
                        .aria_label(format!("{group}: {}", self.title))
                        .aria_toggled(if on { Toggled::True } else { Toggled::False })
                        .tab_index(0)
                        .mt(px(6.0))
                        .gap(px(8.0))
                        .items_start()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .focus_visible(move |toggle| toggle.bg(palette.row_selected))
                        .on_click(cx.listener(move |options, _, _, cx| {
                            options.save(key, (!on).into(), cx);
                        }))
                        .child(check_mark(on, palette).mt(px(2.0)))
                        .child(div().flex_1().min_w_0().child(detail)),
                )
            }
            OptionControl::Patterns => row.child(detail).child(
                option_box(palette).w_full().max_w(px(420.0)).child(
                    Input::new(patterns)
                        .small()
                        .appearance(false)
                        .bordered(false),
                ),
            ),
            OptionControl::Number(_) | OptionControl::Choice(_) => {
                let chosen = serde_json::to_value(value).unwrap_or_default();
                let choices = self.choices().into_iter();
                let label = choices
                    .filter(|(choice, _)| *choice == chosen)
                    .map(|(_, label)| label)
                    .next()
                    .unwrap_or_default();
                row.child(detail).child(
                    option_box(palette)
                        .id(key)
                        .debug_selector(move || format!("option-choice-{key}"))
                        .role(Role::ComboBox)
                        .aria_label(format!("{group}: {}, {label}", self.title))
                        .tab_index(0)
                        .w(px(CONTROL_WIDTH_PX))
                        .justify_between()
                        .cursor_pointer()
                        .focus_visible(move |select| select.border_color(palette.accent))
                        .on_click(cx.listener(move |options, event: &ClickEvent, _, cx| {
                            options.open_menu(OpenMenu::Choices(self), event.position(), cx);
                        }))
                        .child(label)
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(13.0))
                                .text_color(palette.text_muted),
                        ),
                )
            }
        }
        .child(more)
        .into_any_element()
    }
}

pub(super) fn option_box(palette: SagePalette) -> gpui::Div {
    h_flex()
        .mt(px(9.0))
        .h(px(30.0))
        .px(px(8.0))
        .items_center()
        .rounded(px(6.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(palette.hairline)
        .text_size(px(12.5))
}
