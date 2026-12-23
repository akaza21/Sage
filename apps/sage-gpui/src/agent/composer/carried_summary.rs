use std::fmt::Write as _;

use gpui::{
    AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::queued::set_textarea_value_at_cursor;
use super::{ComposerPopover, ComposerView};
use crate::popover::{PopoverDismissRegistry, popover_surface};
use crate::state::{CarriedLoad, ComposerContextChip, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ghost_icon_button};

pub(super) struct CarriedEditor {
    state: Entity<WorkbenchState>,
    chip_id: String,
    input: Entity<TextareaState>,
    _changes: Subscription,
}

impl CarriedEditor {
    fn new(
        state: Entity<WorkbenchState>,
        chat_key: String,
        chip_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 14)
                .placeholder("Write what the new thread should know. Left empty, nothing is sent.")
        });
        set_textarea_value_at_cursor(&input, text, 0, window, cx);
        let changes = cx.subscribe(&input, move |editor, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                editor.state.update(cx, |s, cx| {
                    s.edit_carried_summary(&chat_key, &editor.chip_id, text, cx);
                });
            }
        });
        Self {
            state,
            chip_id,
            input,
            _changes: changes,
        }
    }
}

impl Render for CarriedEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.read(cx).palette();
        popover_surface(&p)
            .debug_selector(|| "carried-editor".to_owned())
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(p.text_primary)
                    .child("Summary sent with your message"),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(p.text_secondary)
                    .child(
                        "Taken from the old thread: its first and latest request, last answer and \
                         changed files. Edit it freely. The old thread stays as it is.",
                    ),
            )
            .child(
                div()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(p.hairline_strong)
                    .bg(p.subcard)
                    .p(px(8.0))
                    .child(Textarea::new(&self.input).appearance(false).bordered(false)),
            )
    }
}

impl ComposerView {
    pub(super) fn is_carried_editor_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        let editor = self.carried_editor.as_ref();
        editor.is_some_and(|editor| {
            let input = &editor.read(cx).input;
            input.focus_handle(cx).is_focused(window)
        })
    }

    fn edit_carried(&mut self, chip_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.carried_editor.as_ref();
        if shown.is_some_and(|editor| editor.read(cx).chip_id != chip_id) {
            PopoverDismissRegistry::clear_outside_dismiss(cx);
            self.close_popover_silent(cx);
        }
        self.toggle_popover(ComposerPopover::Carried, window, cx);
        let s = self.state.read(cx);
        let mut chips = s.context_chips_for(&self.active_chat_key).iter();
        let Some(chip) = chips.find(|chip| chip.id == chip_id) else {
            return;
        };
        if self.active_popover != Some(ComposerPopover::Carried) {
            return;
        }
        let (state, key) = (self.state.clone(), self.active_chat_key.clone());
        let (id, text) = (chip.id.clone(), chip.payload.clone());
        let editor = cx.new(|cx| CarriedEditor::new(state, key, id, text, window, cx));
        let focus = editor.read(cx).input.focus_handle(cx);
        window.focus(&focus, cx);
        self.carried_editor = Some(editor);
    }
}

fn carried_row(id: String, label: &str, detail: &str, p: &SagePalette) -> Stateful<Div> {
    h_flex()
        .id(SharedString::from(id))
        .mx(px(10.0))
        .mt(px(9.0))
        .h(px(30.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(9.0))
        .bg(p.row_selected)
        .text_size(px(12.0))
        .text_color(p.text_body)
        .child(
            Icon::new(AssetIcon::GitBranch)
                .size(px(13.0))
                .text_color(p.text_muted),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .child(div().min_w_0().truncate().child(label.to_owned()))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(relative(0.6))
                        .truncate()
                        .child(detail.to_owned()),
                ),
        )
}

fn row_action(id: &'static str, label: &'static str, p: &SagePalette) -> Stateful<Div> {
    let accent = p.accent;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_shrink_0()
        .px(px(6.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |s| s.border_color(accent))
        .text_color(p.accent_text)
        .labeled(label)
        .child(label)
}

pub(super) fn render_carried_rows(
    workbench: &WorkbenchState,
    chat_key: &str,
    chips: &[ComposerContextChip],
    load: Option<&CarriedLoad>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    p: &SagePalette,
) -> Vec<Stateful<Div>> {
    let mut rows: Vec<_> = chips
        .iter()
        .filter(|chip| chip.is_carried())
        .map(|chip| {
            let (editor, id) = (composer.clone(), chip.id.clone());
            let (state, key, removed) = (state.clone(), chat_key.to_owned(), id.clone());
            let (hover, accent) = (p.row_hover, p.accent);
            let (title, detail) = chip.label.rsplit_once(" · ").unwrap_or((&chip.label, ""));
            let detail = format!(" · {detail}");
            let goes_to = (workbench.new_agent_for_carried(chat_key, chip))
                .map(|agent| format!("Goes to {agent}"));
            let mut spoken = format!("Read or change: {}", chip.label);
            if let Some(goes_to) = &goes_to {
                let _ = write!(spoken, ". {goes_to}");
            }
            carried_row(format!("carried-{id}"), title, &detail, p)
                .debug_selector(|| "carried-summary".to_owned())
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tab_index(0)
                .focus_visible(move |s| s.border_color(accent))
                .labeled(spoken)
                .on_click(move |_, window, cx| {
                    editor.update(cx, |c, cx| c.edit_carried(&id, window, cx));
                })
                .children(goes_to.map(|goes_to| {
                    div()
                        .debug_selector(|| "carried-goes-to".to_owned())
                        .flex_shrink_0()
                        .text_color(p.text_muted)
                        .child(goes_to)
                }))
                .child(
                    ghost_icon_button(
                        format!("carried-remove-{removed}"),
                        IconName::Close,
                        "Remove summary",
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        state.update(cx, |s, cx| s.remove_context_chip(&key, &removed, cx));
                    }),
                )
        })
        .collect();
    if let Some(load) = load {
        let label = match &load.error {
            None => format!("Putting together a summary of {}…", load.title),
            Some(error) => format!("No summary: {error} · {}", load.title),
        };
        let (retry, by_hand, stop) = (state.clone(), composer.clone(), state.clone());
        rows.push(
            carried_row("carried-load".to_owned(), &label, "", p)
                .debug_selector(|| "carried-load".to_owned())
                .when(!load.is_loading(), |row| {
                    row.child(row_action("carried-retry", "Try again", p).on_click(
                        move |_, _, cx| retry.update(cx, |s, cx| s.retry_carried_summary(cx)),
                    ))
                    .child(
                        row_action("carried-by-hand", "Write it yourself", p).on_click(
                            move |_, window, cx| {
                                by_hand.update(cx, |c, cx| {
                                    let write = WorkbenchState::write_carried_summary_by_hand;
                                    if let Some(id) = c.state.update(cx, write) {
                                        c.edit_carried(&id, window, cx);
                                    }
                                });
                            },
                        ),
                    )
                })
                .child(
                    ghost_icon_button(
                        "carried-stop",
                        IconName::Close,
                        "Continue without a summary",
                    )
                    .on_click(move |_, _, cx| stop.update(cx, |s, cx| s.drop_carried_load(cx))),
                ),
        );
    }
    rows
}
