//! One option: its name, what it does, its control and the gear with Reset and Copy.

use gpui::{
    AnyElement, ClickEvent, Context, Entity, Role, SharedString, accesskit::Toggled, div,
    prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::EditorValue;

use super::editor_choices::{EditorOption, OptionControl};
use super::editor_options::{EditorOptions, Layer, OpenMenu, option_box};
use crate::popover::{BoundsCell, anchor_from_button_bounds, bounds_tracker};
use crate::theme::SagePalette;
use crate::ui::{
    ContextMenuItem, KeyboardStop as _, check_mark, copy_and_toast, ghost_icon_button,
};

const CONTROL_WIDTH_PX: f32 = 200.0;

impl EditorOptions {
    pub(super) fn choice_menu(
        option: &'static EditorOption,
        options: &Entity<EditorOptions>,
        value: &serde_json::Value,
    ) -> Vec<Vec<ContextMenuItem>> {
        let items = option.choices().into_iter().map(|(choice, label)| {
            let options = options.clone();
            let is_chosen = choice == *value;
            ContextMenuItem::new(label, label, move |_, cx| {
                options.update(cx, |options, cx| {
                    options.save(option.key, choice.clone(), cx)
                });
            })
            .keys(if is_chosen { "✓" } else { "" })
        });
        vec![items.collect()]
    }

    pub(super) fn more_menu(
        option: &'static EditorOption,
        options: &Entity<EditorOptions>,
        value: &serde_json::Value,
        is_modified: bool,
    ) -> Vec<Vec<ContextMenuItem>> {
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
                    resets.update(cx, |options, cx| options.reset(option.key, cx));
                })
                .only_if(is_modified),
            ],
            vec![
                copy(
                    "option-copy-id",
                    "Copy Setting ID",
                    option.key.to_owned(),
                    "Copied the setting ID",
                ),
                copy(
                    "option-copy-json",
                    "Copy Setting as JSON",
                    format!("\"{}\": {value}", option.key),
                    "Copied the setting",
                ),
            ],
        ]
    }

    pub(super) fn render_option(
        &self,
        option: &'static EditorOption,
        group: &'static str,
        value: &EditorValue,
        is_modified: bool,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = option.key;
        let state = self.state.read(cx);
        let wins_elsewhere =
            self.layer(cx) == Layer::User && state.editor_setting_layers.project.contains_key(key);
        let signs = [
            is_modified.then_some("\u{a0}(Modified)"),
            wins_elsewhere.then_some("\u{a0}(This project uses its own value)"),
        ];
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
            .child(div().font_semibold().child(option.title))
            .children(signs.into_iter().flatten().map(|sign| {
                div()
                    .text_size(px(11.0))
                    .italic()
                    .text_color(palette.text_muted)
                    .child(sign)
            }));
        let detail = div()
            .text_size(px(12.5))
            .line_height(px(18.0))
            .text_color(palette.text_secondary)
            .child(option.detail);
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
        let gear = BoundsCell::default();
        let more = div()
            .absolute()
            .right(px(8.0))
            .top(px(8.0))
            .child(bounds_tracker(gear.clone()))
            .child(
                ghost_icon_button(
                    SharedString::from(format!("{key}-more")),
                    IconName::Settings,
                    "More Actions",
                )
                .opacity(0.0)
                .group_hover(hover_group, |more| more.opacity(1.0))
                .focus_visible(|more| more.opacity(1.0))
                .on_click(cx.listener(
                    move |options, event: &ClickEvent, _, cx| {
                        options.open_menu(
                            OpenMenu::More(option),
                            anchor_from_button_bounds(&gear, event.position()),
                            cx,
                        );
                    },
                )),
            );
        match &option.control {
            OptionControl::Toggle => {
                let on = *value == EditorValue::Bool(true);
                row.child(
                    h_flex()
                        .id(key)
                        .debug_selector(move || format!("option-toggle-{key}"))
                        .role(Role::CheckBox)
                        .aria_label(format!("{group}: {}", option.title))
                        .aria_toggled(if on { Toggled::True } else { Toggled::False })
                        .tab_index(0)
                        .show_when_reached()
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
                option_box(palette)
                    .debug_selector(|| "option-patterns".to_owned())
                    .w_full()
                    .max_w(px(420.0))
                    .child(
                        Input::new(&self.patterns)
                            .aria_label(format!("{group}: {}", option.title))
                            .small()
                            .appearance(false)
                            .bordered(false),
                    ),
            ),
            OptionControl::Number(_) | OptionControl::Choice(_) => {
                let chosen = serde_json::to_value(value).unwrap_or_default();
                let choices = option.choices().into_iter();
                let field = BoundsCell::default();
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
                        .aria_label(format!("{group}: {}, {label}", option.title))
                        .tab_index(0)
                        .show_when_reached()
                        .w(px(CONTROL_WIDTH_PX))
                        .justify_between()
                        .cursor_pointer()
                        .focus_visible(move |select| select.border_color(palette.accent))
                        .child(bounds_tracker(field.clone()))
                        .on_click(cx.listener(move |options, event: &ClickEvent, _, cx| {
                            options.open_menu(
                                OpenMenu::Choices(option),
                                anchor_from_button_bounds(&field, event.position()),
                                cx,
                            );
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
