use gpui::{App, Context, Div, Entity, EntityId, Focusable as _, Window, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::input::{Input, InputState};
use gpui_component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

use super::code_tab_find::{FindWidget, MAX_FIND_MATCHES};

const TRAILING_WIDTH: f32 = 147.0;
pub(super) const MODES: [(&str, IconName, &str); 3] = [
    ("code-find-case", IconName::CaseSensitive, "Match Case"),
    ("code-find-word", IconName::WholeWord, "Match Whole Word"),
    ("code-find-regex", IconName::Regex, "Use Regular Expression"),
];

pub(super) fn field(
    input: &Entity<InputState>,
    invalid: bool,
    palette: SagePalette,
    window: &Window,
    cx: &App,
) -> Div {
    let border = if invalid {
        palette.danger
    } else if input.focus_handle(cx).is_focused(window) {
        palette.accent
    } else {
        palette.hairline_strong
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .h(px(26.0))
        .pl(px(6.0))
        .pr(px(2.0))
        .gap(px(2.0))
        .rounded(px(4.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(border)
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .text_size(px(13.0))
                    .p_0(),
            ),
        )
}

pub(super) fn find_button(
    name: &'static str,
    id: EntityId,
    icon: IconName,
    label: &'static str,
) -> Button {
    ghost_icon_button((name, id), Icon::new(icon).size(px(14.0)), label)
        .debug_selector(move || name.into())
        .size(px(22.0))
        .tab_index(1)
}

pub(super) fn mode_button(
    name: &'static str,
    id: EntityId,
    icon: IconName,
    label: &'static str,
    on: bool,
    palette: SagePalette,
) -> Button {
    find_button(name, id, icon, label)
        .size(px(20.0))
        .toggled(on)
        .border_1()
        .when(on, |button| {
            button
                .bg(palette.accent_surface)
                .border_color(palette.accent)
        })
}

impl FindWidget {
    fn count_label(&self) -> String {
        match self.matches.len() {
            0 => "No results".to_owned(),
            MAX_FIND_MATCHES => format!("{} of {MAX_FIND_MATCHES}+", self.current + 1),
            total => format!("{} of {total}", self.current + 1),
        }
    }

    fn render_find_row(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = cx.entity_id();
        let none = self.matches.is_empty();
        let failed = none && !self.query.read(cx).value().is_empty();
        let modes = MODES
            .into_iter()
            .enumerate()
            .map(|(mode, (name, icon, label))| {
                mode_button(name, id, icon, label, self.modes[mode], palette)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_mode(mode, cx)))
            });
        h_flex()
            .gap(px(3.0))
            .child(field(&self.query, self.error.is_some(), palette, window, cx).children(modes))
            .child(
                h_flex()
                    .w(px(TRAILING_WIDTH))
                    .flex_shrink_0()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex_1()
                            .pl(px(3.0))
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .text_color(if failed {
                                palette.danger
                            } else {
                                palette.text_secondary
                            })
                            .child(self.count_label()),
                    )
                    .child(
                        find_button(
                            "code-find-prev",
                            id,
                            IconName::ArrowUp,
                            "Previous match (Shift+Enter)",
                        )
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                    )
                    .child(
                        find_button(
                            "code-find-next",
                            id,
                            IconName::ArrowDown,
                            "Next match (Enter)",
                        )
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                    )
                    .child(
                        find_button("code-find-close", id, IconName::X, "Close find (Escape)")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }

    fn render_replace_row(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = cx.entity_id();
        let none = self.matches.is_empty();
        h_flex()
            .gap(px(3.0))
            .child(field(&self.replacement, false, palette, window, cx))
            .child(
                h_flex()
                    .w(px(TRAILING_WIDTH))
                    .flex_shrink_0()
                    .gap(px(3.0))
                    .child(
                        find_button("code-replace-one", id, IconName::Replace, "Replace (Enter)")
                            .disabled(none)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.replace_current(window, cx);
                            })),
                    )
                    .child(
                        find_button(
                            "code-replace-all",
                            id,
                            IconName::ReplaceAll,
                            crate::platform::label(
                                "Replace all (Cmd+Alt+Enter)",
                                "Replace all (Ctrl+Alt+Enter)",
                            ),
                        )
                        .disabled(none)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.replace_all(window, cx);
                        })),
                    ),
            )
    }
}

impl Render for FindWidget {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_open() {
            return div();
        }
        let palette = self.state.read(cx).palette();
        let chevron = if self.replace_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        h_flex()
            .occlude()
            .tab_group()
            .items_stretch()
            .w(px(419.0))
            .max_w_full()
            .pt(px(4.0))
            .pr(px(4.0))
            .pb(px(5.0))
            .pl(px(2.0))
            .gap(px(2.0))
            .rounded_b(px(8.0))
            .bg(palette.popover)
            .border_1()
            .border_t_0()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .child(
                find_button(
                    "code-find-replace-row",
                    cx.entity_id(),
                    chevron,
                    "Toggle Replace",
                )
                .toggled(self.replace_open)
                .w(px(18.0))
                .h_full()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_replace(cx))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .child(self.render_find_row(palette, window, cx))
                    .when(self.replace_open, |rows| {
                        rows.child(self.render_replace_row(palette, window, cx))
                    })
                    .children(self.error.clone().map(|error| {
                        div()
                            .text_size(px(12.0))
                            .text_color(palette.danger)
                            .child(error)
                    })),
            )
    }
}
