//! Settings' Keyboard Shortcuts page: every command with its keys.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{h_flex, v_flex};

use super::ui::{search_box, section_header};
use crate::shell::{all_commands, all_keys_of};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::key_caps;

const KEYS_WIDTH: f32 = 230.0;

const FIXED: [(&str, &str); 4] = [
    ("Close What Is Open", "Escape"),
    ("Files: Move in the List", "Arrows"),
    ("Files: Open", "Enter"),
    ("Terminal: Copy and Paste", TERMINAL_CLIPBOARD),
];
const TERMINAL_CLIPBOARD: &str = crate::platform::label("⌘C / ⌘V", "Ctrl+Shift+C / Ctrl+Shift+V");

struct ShortcutRow {
    label: &'static str,
    keys: Vec<String>,
}

pub(super) struct ShortcutsPage {
    state: Entity<WorkbenchState>,
    search: Entity<InputState>,
    rows: Vec<ShortcutRow>,
    _search_changed: Subscription,
}

impl ShortcutsPage {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts"));
        let _search_changed = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.list_commands(cx);
            }
        });
        let mut page = Self {
            state,
            search,
            rows: Vec::new(),
            _search_changed,
        };
        page.list_commands(cx);
        page
    }

    fn list_commands(&mut self, cx: &mut Context<Self>) {
        let wanted = self.search.read(cx).value().to_lowercase();
        let commands = all_commands().map(|command| ShortcutRow {
            label: command.label,
            keys: all_keys_of(command.action, cx),
        });
        let fixed = FIXED.iter().map(|(label, keys)| ShortcutRow {
            label,
            keys: keys.split(" / ").map(str::to_owned).collect(),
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
}

impl Render for ShortcutsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let head = line("Command".into(), div().child("Shortcut"))
            .h(px(32.0))
            .border_b_1()
            .border_color(palette.hairline)
            .font_weight(gpui::FontWeight::SEMIBOLD);
        v_flex()
            .gap(px(12.0))
            .child(section_header(
                "Keyboard Shortcuts",
                "Every command and the keys that run it.",
                palette,
            ))
            .child(search_box(&self.search, palette))
            .child(
                v_flex()
                    .text_size(px(13.0))
                    .text_color(palette.text_primary)
                    .child(head)
                    .children(self.rows.iter().map(|row| render_row(row, palette))),
            )
    }
}

fn line(label: SharedString, keys: impl IntoElement) -> gpui::Div {
    h_flex()
        .w_full()
        .px(px(8.0))
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(div().w(px(KEYS_WIDTH)).flex_shrink_0().child(keys))
}

fn render_row(row: &ShortcutRow, palette: SagePalette) -> impl IntoElement + use<> {
    let keys = row.keys.iter().map(|keys| key_caps(keys, palette));
    line(row.label.into(), h_flex().gap(px(10.0)).children(keys))
        .id(row.label)
        .debug_selector({
            let label = row.label;
            move || format!("shortcut-{label}")
        })
        .h(px(24.0))
        .rounded(px(4.0))
        .hover(move |line| line.bg(palette.row_hover))
}
