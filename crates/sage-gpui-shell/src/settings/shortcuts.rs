//! Settings' Keyboard Shortcuts page: every command with its keys, and the way to change them.

mod record_box;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_core::error::AppResult;
use sage_workbench_store::SettingsStore;

use self::record_box::RecordBox;

use super::ui::{search_box, section_header};
use crate::shell::{ChosenKeys, Command, all_commands, all_keys_of, choose_keys, reset_keys};
use gpui_kit_assets::IconName as AssetIcon;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, key_caps, quiet_button, toast};

const KEYS_WIDTH: f32 = 230.0;
const SOURCE_WIDTH: f32 = 90.0;
const BUTTON_SIZE: f32 = 20.0;

const FIXED: [(&str, &str); 5] = [
    ("Close What Is Open", "Escape"),
    ("Files: Move in the List", "Arrows"),
    ("Files: Open", "Enter"),
    ("Terminal: Copy and Paste", TERMINAL_CLIPBOARD),
    (
        "Terminal: Find",
        sage_gpui_core::platform::label("⌘F", "Ctrl+Shift+F"),
    ),
];
const TERMINAL_CLIPBOARD: &str =
    sage_gpui_core::platform::label("⌘C / ⌘V", "Ctrl+Shift+C / Ctrl+Shift+V");

struct ShortcutRow {
    label: &'static str,
    keys: Vec<String>,
    command: Option<&'static Command>,
    is_chosen: bool,
}

pub(super) struct ShortcutsPage {
    state: Entity<WorkbenchState>,
    search: Entity<InputState>,
    rows: Vec<ShortcutRow>,
    recording: Option<RecordBox>,
    last_pressed_row: Option<&'static str>,
    _list_changed: [Subscription; 2],
}

impl ShortcutsPage {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts"));
        let search_changed = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.list_commands(cx);
            }
        });
        let mut page = Self {
            state,
            search,
            rows: Vec::new(),
            recording: None,
            last_pressed_row: None,
            _list_changed: [
                search_changed,
                cx.observe_global::<ChosenKeys>(Self::show_new_keys),
            ],
        };
        page.list_commands(cx);
        page
    }

    pub(super) fn set_filter(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = query.to_owned();
        self.search
            .update(cx, |input, cx| input.set_value(value, window, cx));
        self.list_commands(cx);
    }

    fn list_commands(&mut self, cx: &mut Context<Self>) {
        let wanted = self.search.read(cx).value().to_lowercase();
        let commands = all_commands().map(|command| ShortcutRow {
            label: command.label,
            keys: all_keys_of(command.action, cx),
            command: Some(command).filter(|command| command.can_change_keys()),
            is_chosen: command.has_chosen_keys(cx),
        });
        let fixed = FIXED.iter().map(|(label, keys)| ShortcutRow {
            label,
            keys: keys.split(" / ").map(str::to_owned).collect(),
            command: None,
            is_chosen: false,
        });
        let mut rows: Vec<_> = commands.chain(fixed).collect();
        rows.retain(|row| {
            let mut words = row.keys.iter().map(String::as_str).chain([row.label]);
            words.any(|word| word.to_lowercase().contains(&wanted))
        });
        rows.sort_by_key(|row| (row.keys.is_empty(), row.label));
        self.rows = rows;
        cx.notify();
    }

    fn show_new_keys(&mut self, cx: &mut Context<Self>) {
        for row in &mut self.rows {
            if let Some(command) = row.command {
                row.keys = all_keys_of(command.action, cx);
                row.is_chosen = command.has_chosen_keys(cx);
            }
        }
        cx.notify();
    }

    fn change_store<R>(
        &self,
        cx: &mut App,
        change: impl FnOnce(&SettingsStore, &mut App) -> AppResult<R>,
    ) -> Option<R> {
        let runtime = self.state.read(cx).runtime.clone();
        change(runtime.settings(), cx)
            .inspect_err(|error| {
                let message = format!("The shortcut was not saved: {error}");
                toast(&self.state, message, true, cx);
            })
            .ok()
    }

    fn clear(&self, command: &Command, cx: &mut App) {
        self.change_store(cx, |store, cx| choose_keys(command, None, store, cx));
    }

    fn reset(&self, command: &Command, cx: &mut App) -> bool {
        let taken = self.change_store(cx, |store, cx| reset_keys(command, store, cx));
        if let Some(Some(other)) = taken {
            let message = format!(
                "\"{}\" uses these keys now. Change or reset it first.",
                other.label
            );
            toast(&self.state, message, true, cx);
        }
        matches!(taken, Some(None))
    }

    fn render_row(
        &self,
        row: &ShortcutRow,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let label = row.label;
        let button = |id: &str, icon: Icon, name| {
            quiet_button(format!("shortcut-{id}-{label}"), icon, name, &palette)
                .debug_selector(|| format!("shortcut-{id}-{label}"))
                .size(px(BUTTON_SIZE))
                .tab_index(0)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.last_pressed_row = None;
                        cx.stop_propagation();
                    }),
                )
                .border_1()
                .border_color(gpui::transparent_black())
                .opacity(0.0)
                .group_hover(label, |button| button.opacity(1.0))
                .show_when_reached()
                .focus_visible(move |button| button.opacity(1.0).border_color(palette.accent))
        };
        let change = row.command.map(|command| {
            let (icon, name) = if row.keys.is_empty() {
                (Icon::new(IconName::Plus), "Add shortcut")
            } else {
                (Icon::new(AssetIcon::Pencil), "Change shortcut")
            };
            button("change", icon, name)
                .on_click(cx.listener(move |this, _, window, cx| this.record(command, window, cx)))
        });
        let clear = row.command.filter(|_| !row.keys.is_empty()).map(|command| {
            button("clear", Icon::new(IconName::Close), "Clear shortcut").on_click(cx.listener(
                move |this, click: &ClickEvent, window, cx| {
                    this.clear(command, cx);
                    if click.is_keyboard() {
                        window.focus_prev(cx);
                    }
                },
            ))
        });
        let has_keys = !row.keys.is_empty();
        let reset = row.command.filter(|_| row.is_chosen).map(|command| {
            button("reset", Icon::new(IconName::Undo2), "Reset to default").on_click(cx.listener(
                move |this, click: &ClickEvent, window, cx| {
                    if this.reset(command, cx) && click.is_keyboard() {
                        window.focus_prev(cx);
                        if has_keys {
                            window.focus_prev(cx);
                        }
                    }
                },
            ))
        });
        let keys = row.keys.iter().map(|keys| key_caps(keys, palette));
        let source = match (row.is_chosen, row.keys.is_empty()) {
            (true, _) => "User",
            (false, false) => "System",
            (false, true) => "",
        };
        line(
            change,
            label.into(),
            h_flex()
                .flex_wrap()
                .gap_x(px(10.0))
                .gap_y(px(2.0))
                .children(keys)
                .children(clear),
            h_flex()
                .gap(px(4.0))
                .text_color(palette.text_muted)
                .child(source)
                .children(reset),
        )
        .id(label)
        .group(label)
        .debug_selector(move || format!("shortcut-{label}"))
        .min_h(px(24.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .hover(move |line| line.bg(palette.row_hover))
        .when_some(row.command, |line, command| {
            line.on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                let was_pressed = this.last_pressed_row.replace(label) == Some(label);
                if was_pressed && click.click_count() == 2 {
                    this.record(command, window, cx);
                }
            }))
        })
    }
}

impl Render for ShortcutsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let head = line(None, "Command".into(), "Shortcut", "Source")
            .h(px(34.0))
            .px(px(8.0))
            .border_b_1()
            .border_color(palette.hairline)
            .text_color(palette.text_secondary)
            .font_weight(gpui::FontWeight::SEMIBOLD);
        let rows = self
            .rows
            .iter()
            .map(|row| self.render_row(row, palette, cx));
        v_flex()
            .gap(px(20.0))
            .child(section_header(
                "Keyboard Shortcuts",
                "Every command and the keys that run it. Double-click a row to change its keys.",
                palette,
            ))
            .child(
                search_box(&self.search, palette).debug_selector(|| "shortcut-search".to_owned()),
            )
            .child(
                super::ui::linear_card(palette)
                    .text_size(ui_px(13.0))
                    .text_color(palette.text_primary)
                    .child(head)
                    .child(v_flex().p(px(6.0)).gap(px(1.0)).children(rows).when(
                        self.rows.is_empty(),
                        |list| {
                            list.child(
                                div()
                                    .p(px(10.0))
                                    .text_color(palette.text_muted)
                                    .child("No shortcut matches your search."),
                            )
                        },
                    )),
            )
            .children(self.render_record_box(palette, window, cx))
    }
}

fn line(
    button: Option<Stateful<Div>>,
    label: SharedString,
    keys: impl IntoElement,
    source: impl IntoElement,
) -> Div {
    h_flex()
        .w_full()
        .pr(px(8.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .w(px(30.0))
                .flex_shrink_0()
                .justify_center()
                .children(button),
        )
        .child(div().flex_1().min_w(px(110.0)).child(label))
        .child(div().w(px(KEYS_WIDTH)).min_w(px(110.0)).child(keys))
        .child(div().w(px(SOURCE_WIDTH)).min_w(px(70.0)).child(source))
}
