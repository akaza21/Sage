use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, MoveDown, MoveUp};
use gpui_component::scroll::Scrollbar;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use gpui_kit_assets::IconName as AssetIcon;

use super::QuickOpen;
use super::entries::{Entry, EntryIcon};
use crate::shell::chat_search_text::highlighted_text;
use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::loading::{SpinnerSize, render_spinner};
use sage_gpui_core::state::ActiveOverlay;
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::{first_click, key_caps, status_mark, tinted_icon, words};

impl QuickOpen {
    pub(super) fn retype_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(text.to_owned(), window, cx);
            input.set_selected_range(text.len()..text.len(), cx);
        });
        self.find(window, cx);
    }

    pub(super) fn retype(
        &mut self,
        text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.retype_text(text, window, cx);
    }

    pub(super) fn finish_listing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_listing = false;
        if let Some(beside) = self.enter_when_found.take() {
            self.enter(beside, window, cx);
        }
        cx.notify();
    }

    pub(super) fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.picked = index;
        self.scroll.scroll_to_item(index);
        cx.notify();
    }

    pub(super) fn move_pick(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.entries.len();
        if count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.pick((self.picked + step) % count, cx);
        }
    }

    fn title(&self) -> Option<&'static str> {
        (self.overlay == ActiveOverlay::CustomizeLayout).then_some("Customize Layout")
    }

    fn render_field(&self, palette: &SagePalette, cx: &mut Context<Self>) -> Div {
        let threads = self.searches_threads();
        h_flex()
            .gap(px(8.0))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_pick(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_pick(true, cx)))
            .when(self.title().is_none(), |field| {
                field.child(tinted_icon(
                    IconName::Search,
                    if threads { 15.0 } else { 14.0 },
                    palette.text_secondary,
                ))
            })
            .child(
                Input::new(&self.input)
                    .small()
                    .appearance(false)
                    .p_0()
                    .when(!threads, |input| input.text_size(ui_px(13.0))),
            )
    }

    pub(super) fn row_shell(
        &self,
        index: usize,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hover = palette.fill_soft;
        let thread = self.entries[index].thread();
        let id = thread.map_or_else(
            || ("quick-open", index).into(),
            |(_, chat)| ElementId::from(SharedString::from(chat.to_owned())),
        );
        h_flex()
            .id(id)
            .debug_selector(move || format!("quick-open-{index}"))
            .w_full()
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .when(index == self.picked, |row| row.bg(palette.row_selected))
            .role(Role::Button)
            .on_click(first_click(cx.listener(
                move |this, event: &ClickEvent, window, cx| {
                    this.run(index, event.modifiers().secondary(cx), window, cx);
                },
            )))
    }

    pub(super) fn render_icon(
        &self,
        entry: &Entry,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let glyph = |icon: AssetIcon| {
            tinted_icon(icon, 14.0, palette.text_secondary)
                .flex_shrink_0()
                .into_any_element()
        };
        entry.icon.as_ref().map(|icon| match icon {
            EntryIcon::File => render_file_icon(&entry.label, 14.0, palette),
            EntryIcon::Status(status) => div()
                .flex_shrink_0()
                .size(px(14.0))
                .children(status.map(|status| status_mark(status, palette)))
                .into_any_element(),
            EntryIcon::Artifact(icon) => glyph(*icon),
            EntryIcon::Glyph(icon) => glyph(*icon),
            EntryIcon::Layout(part) => glyph(part.icon(part.is_on(self.state.read(cx)))),
            EntryIcon::Symbol { is_type: true } => glyph(AssetIcon::Box),
            EntryIcon::Symbol { is_type: false } => glyph(AssetIcon::Braces),
        })
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &Entry,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let small = |text: String| words(12.0, palette.text_muted, text).min_w_0().truncate();
        let is_on = match &entry.icon {
            Some(EntryIcon::Layout(part)) => Some(part.is_on(self.state.read(cx))),
            _ => None,
        };
        let mark = entry.mark.as_ref();
        self.row_shell(index, palette, cx)
            .h(px(24.0))
            .pl(px(8.0 + 14.0 * entry.indent as f32))
            .pr(px(8.0))
            .gap(px(7.0))
            .rounded(px(4.0))
            .text_size(ui_px(13.0))
            .text_color(palette.text_primary)
            .aria_label(format!("{} {}", entry.label, entry.detail))
            .when_some(is_on, |row, is_on| row.aria_toggled(is_on.into()))
            .children(self.render_icon(entry, palette, cx))
            .child(div().min_w_0().truncate().child(highlighted_text(
                &entry.label,
                &entry.matches,
                palette,
            )))
            .child(small(entry.detail.clone()).flex_1())
            .children(
                entry
                    .group
                    .clone()
                    .map(|group| words(11.0, palette.accent_text, group).flex_shrink_0()),
            )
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
            .text_size(ui_px(12.0))
            .text_color(palette.text_muted)
            .children(spinner)
            .child(note);
        Some(line.into_any_element())
    }
}

impl Render for QuickOpen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let threads = self.searches_threads();
        let has_recent = threads
            && self.chats.query.trim().is_empty()
            && !self.recent_searches.items().is_empty();
        let (most, room_below): (f32, f32) = if has_recent {
            (300.0, 232.0)
        } else if threads {
            (300.0, 160.0)
        } else {
            (330.0, 90.0)
        };
        let height = f32::from(window.viewport_size().height) - room_below;
        let field = self.render_field(&palette, cx);
        let rows = self.entries.iter().enumerate().map(|(index, entry)| {
            let line = if threads {
                entry.group.clone().map(|group| {
                    h_flex()
                        .h(px(24.0))
                        .pt(px(if index > 0 { 6.0 } else { 2.0 }))
                        .px(px(10.0))
                        .text_size(ui_px(11.5))
                        .font_medium()
                        .text_color(palette.text_muted)
                        .child(group)
                })
            } else {
                (index > 0 && entry.group.is_some())
                    .then(|| div().h(px(1.0)).my(px(4.0)).bg(palette.hairline_strong))
            };
            let row = if threads {
                self.render_thread(index, entry, &palette, cx)
            } else {
                self.render_entry(index, entry, &palette, cx)
            };
            v_flex().flex_shrink_0().children(line).child(row)
        });
        let list = v_flex()
            .id("quick-open-list")
            .max_h(px(most.min(height.max(72.0))))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let scrollbar = Scrollbar::vertical(&self.scroll).id("quick-open-scrollbar");
        let list = div()
            .relative()
            .child(list)
            .child(div().absolute().inset_0().child(scrollbar));
        if threads {
            return self.render_threads(field, list, &palette, cx);
        }
        let field = field
            .h(px(30.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(palette.accent)
            .bg(palette.input_bg);
        v_flex()
            .pt(px(6.0))
            .px(px(7.0))
            .pb(px(7.0))
            .gap(px(6.0))
            .children(self.title().map(|title| {
                h_flex()
                    .h(px(24.0))
                    .justify_center()
                    .text_size(ui_px(13.0))
                    .text_color(palette.text_secondary)
                    .child(title)
            }))
            .child(field)
            .when(!self.entries.is_empty(), |panel| panel.child(list))
            .children(self.render_note(&palette))
    }
}
