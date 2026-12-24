use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, MoveDown, MoveUp};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use gpui_kit_assets::IconName as AssetIcon;

use super::QuickOpen;
use super::entries::{Entry, EntryIcon};
use crate::file_icons::render_file_icon;
use crate::loading::{SpinnerSize, render_spinner};
use crate::shell::chat_search_text::highlighted_text;
use crate::state::ActiveOverlay;
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{first_click, key_caps};

const LIST_HEIGHT: f32 = 330.0;
const ROOM_BELOW: f32 = 90.0;

impl QuickOpen {
    fn title(&self) -> Option<&'static str> {
        (self.overlay == ActiveOverlay::CustomizeLayout).then_some("Customize Layout")
    }

    fn render_field(&self, palette: &SagePalette, cx: &mut Context<Self>) -> Div {
        h_flex()
            .h(px(30.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .gap(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(palette.accent)
            .bg(palette.input_bg)
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_pick(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_pick(true, cx)))
            .when(self.title().is_none(), |field| {
                field.child(
                    Icon::new(IconName::Search)
                        .size(px(14.0))
                        .text_color(palette.text_secondary),
                )
            })
            .child(
                Input::new(&self.input)
                    .small()
                    .appearance(false)
                    .p_0()
                    .text_size(px(13.0)),
            )
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &Entry,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let small = |text: String| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(text)
        };
        let glyph = |icon: AssetIcon| {
            Icon::new(icon)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(palette.text_secondary)
                .into_any_element()
        };
        let is_on = match &entry.icon {
            Some(EntryIcon::Layout(part)) => Some(part.is_on(self.state.read(cx))),
            _ => None,
        };
        let icon = entry.icon.as_ref().map(|icon| match icon {
            EntryIcon::File => render_file_icon(&entry.label, 14.0, palette),
            EntryIcon::Status(status) => div()
                .flex_shrink_0()
                .size(px(14.0))
                .children(status.map(|status| status.icon(palette)))
                .into_any_element(),
            EntryIcon::Glyph(icon) => glyph(*icon),
            EntryIcon::Layout(part) => glyph(part.icon(is_on == Some(true))),
            EntryIcon::Symbol { is_type: true } => glyph(AssetIcon::Box),
            EntryIcon::Symbol { is_type: false } => glyph(AssetIcon::Braces),
        });
        let mark = entry.mark.as_ref();
        let hover = palette.fill_soft;
        h_flex()
            .id(("quick-open", index))
            .debug_selector(move || format!("quick-open-{index}"))
            .w_full()
            .h(px(24.0))
            .pl(px(8.0 + 14.0 * entry.indent as f32))
            .pr(px(8.0))
            .gap(px(7.0))
            .rounded(px(4.0))
            .text_size(px(13.0))
            .text_color(palette.text_primary)
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .when(index == self.picked, |row| row.bg(palette.row_selected))
            .role(Role::Button)
            .aria_label(format!("{} {}", entry.label, entry.detail))
            .when_some(is_on, |row, is_on| row.aria_toggled(is_on.into()))
            .on_click(first_click(cx.listener(
                move |this, event: &ClickEvent, window, cx| {
                    this.run(index, event.modifiers().secondary(cx), window, cx);
                },
            )))
            .children(icon)
            .child(div().min_w_0().truncate().child(highlighted_text(
                &entry.label,
                &entry.matches,
                palette,
            )))
            .child(small(entry.detail.clone()).flex_1())
            .children(entry.group.clone().map(|group| {
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(palette.accent_text)
                    .child(group)
            }))
            .children(mark.map(|mark| harness_mark(mark, 13.0, palette)))
            .child(key_caps(&entry.shortcut, *palette))
    }

    fn render_note(&self, palette: &SagePalette) -> Option<AnyElement> {
        let note = match self.note {
            Some(note) => note,
            None if self.is_listing && self.entries.is_empty() => "Searching…",
            None if self.entries.is_empty() => "No matching results",
            None => return None,
        };
        let spinner = self.is_listing.then(|| {
            render_spinner(
                "quick-open-spinner",
                SpinnerSize::Xs,
                palette.text_muted,
                true,
            )
        });
        let line = h_flex()
            .px(px(8.0))
            .py(px(4.0))
            .gap(px(7.0))
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .children(spinner)
            .child(note);
        Some(line.into_any_element())
    }
}

impl Render for QuickOpen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let height = f32::from(window.viewport_size().height) - ROOM_BELOW;
        let field = self.render_field(&palette, cx);
        let rows = self.entries.iter().enumerate().map(|(index, entry)| {
            let line = (index > 0 && entry.group.is_some())
                .then(|| div().h(px(1.0)).my(px(4.0)).bg(palette.hairline_strong));
            v_flex()
                .flex_shrink_0()
                .children(line)
                .child(self.render_entry(index, entry, &palette, cx))
        });
        let list = v_flex()
            .id("quick-open-list")
            .max_h(px(LIST_HEIGHT.min(height.max(72.0))))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let scrollbar = Scrollbar::vertical(&self.scroll).id("quick-open-scrollbar");
        v_flex()
            .pt(px(6.0))
            .px(px(7.0))
            .pb(px(7.0))
            .gap(px(6.0))
            .children(self.title().map(|title| {
                h_flex()
                    .h(px(24.0))
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(palette.text_secondary)
                    .child(title)
            }))
            .child(field)
            .when(!self.entries.is_empty(), |panel| {
                let scrollbar = div().absolute().inset_0().child(scrollbar);
                panel.child(div().relative().child(list).child(scrollbar))
            })
            .children(self.render_note(&palette))
    }
}
