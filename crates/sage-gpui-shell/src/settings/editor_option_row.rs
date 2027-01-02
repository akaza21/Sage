//! One option: its name, what it does, its control and the gear with Reset and Copy.

use gpui::{
    AnyElement, ClickEvent, Context, Entity, Role, SharedString, Window, accesskit::Toggled, div,
    prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::EditorValue;

use super::editor_choices::{EditorOption, OptionControl};
use super::editor_options::{EditorOptions, Layer, OpenMenu, option_box};
use sage_gpui_core::popover::{BoundsCell, anchor_from_button_bounds, bounds_tracker};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    ContextMenuItem, KeyboardStop as _, check_mark, copy_and_toast, ghost_icon_button, tinted_icon,
    words,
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
            is_modified.then_some(("Modified", palette.accent_text)),
            wins_elsewhere.then_some(("Overridden in workspace", palette.text_muted)),
        ];
        let hover_group = SharedString::from(format!("option-{key}"));
        let title = h_flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(6.0))
            .text_size(ui_px(13.0))
            .line_height(ui_px(18.0))
            .child(
                div()
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(option.title),
            )
            .children(
                signs
                    .into_iter()
                    .flatten()
                    .map(|(sign, color)| words(11.0, color, format!("· {sign}"))),
            );
        let detail = words(12.0, palette.text_muted, option.detail).line_height(ui_px(17.5));
        let row = v_flex()
            .group(hover_group.clone())
            .debug_selector(move || format!("option-{key}-{is_modified}"))
            .relative()
            .w_full()
            .pl(px(16.0))
            .pr(px(36.0))
            .py(px(12.0))
            .hover(move |row| row.bg(palette.row_hover))
            .when(is_modified, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.0))
                        .bottom(px(8.0))
                        .w(px(3.0))
                        .rounded_r(px(2.0))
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
                        .child(tinted_icon(IconName::ChevronDown, 13.0, palette.text_muted)),
                )
            }
        }
        .child(more)
        .into_any_element()
    }

    pub(super) fn render_menu(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, at) = self.menu?;
        let options = cx.entity();
        let settings = self.shown_settings(cx);
        let value = |option: &EditorOption| {
            serde_json::to_value(settings.get(option.key)).unwrap_or_default()
        };
        let (id, groups) = match menu {
            OpenMenu::Choices(option) => (
                "editor-option-choices",
                Self::choice_menu(option, &options, &value(option)),
            ),
            OpenMenu::More(option) => (
                "editor-option-more",
                Self::more_menu(
                    option,
                    &options,
                    &value(option),
                    self.is_modified(option, cx),
                ),
            ),
            OpenMenu::Filter => {
                let item = |label, text| {
                    let options = options.clone();
                    ContextMenuItem::new(label, label, move |window, cx| {
                        options.update(cx, |options, cx| options.search_for(text, window, cx));
                    })
                };
                (
                    "editor-options-filter",
                    vec![
                        vec![item("Modified", super::editor_options::MODIFIED)],
                        super::editor_choices::GROUPS
                            .iter()
                            .map(|group| item(group, group))
                            .collect(),
                    ],
                )
            }
        };
        let menu = sage_gpui_core::ui::ContextMenu::new(id, at, groups).width(200.0);
        let close =
            sage_gpui_core::popover::closing(&cx.entity(), |options| options.menu.take().is_some());
        Some(menu.render(palette, window, close, cx))
    }

    pub(super) fn render_group(
        &self,
        group: usize,
        options: &[&'static EditorOption],
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use gpui_component::ActiveTheme as _;
        let settings = self.shown_settings(cx).clone();
        let mono = cx.theme().mono_font_family.clone();
        let rows: Vec<AnyElement> = options
            .iter()
            .filter_map(|option| {
                let value = settings.get(option.key)?;
                let is_modified = self.is_modified(option, cx);
                let name = super::editor_choices::GROUPS[group];
                Some(self.render_option(option, name, value, is_modified, palette, cx))
            })
            .collect();
        let card = rows.into_iter().enumerate().fold(
            super::ui::linear_card(palette),
            |card, (idx, row)| {
                card.when(idx > 0, |c| c.child(super::ui::divider(palette)))
                    .child(row)
            },
        );
        let name = super::editor_choices::GROUPS[group];
        if group == 0 {
            let preview =
                super::editor_preview::render_live_code_preview(&settings, &mono, palette);
            let split = h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_start()
                .gap(px(14.0))
                .child(div().flex_1().min_w(px(280.0)).child(card))
                .child(
                    div()
                        .w(px(296.0))
                        .flex_shrink_0()
                        .max_w_full()
                        .child(preview),
                );
            return super::ui::card_section(name, None, split, palette).into_any_element();
        }
        super::ui::card_section(name, None, card, palette).into_any_element()
    }
}
