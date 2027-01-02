//! The card of the files a turn changed, with a button to review them.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, tooltip::Tooltip};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::{FileChangeProjection, FileOperation};
use sage_core::text::counted;

use super::finished_work::TurnReview;
use super::folds::{folds, is_open};
use super::format::{
    changed_file_name, collect_turn_file_changes, file_to_open, is_outside_project,
};
use super::items::subcard_box;
use super::turn_ctx::TurnRenderCtx;
use crate::agent::widgets::{file_badges, open_review_in_editor_button_for_turn};
use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use sage_gpui_core::ui::{change_counts, fold_icon, words};

const FILES_SHOWN_AT_FIRST: usize = 3;

pub(super) fn render_file_edits_card(ctx: &TurnRenderCtx<'_>) -> Option<AnyElement> {
    let (changes, more_files) = collect_turn_file_changes(ctx.turn.items.as_slice());
    if changes.is_empty() {
        return None;
    }
    let (pane_ref, palette) = (ctx.pane_ref, ctx.palette);
    let turn_id = ctx.turn.id.as_str();
    let place = format!("{}-{turn_id}", pane_ref.slot.tag());
    let key = format!("{}-diff-{turn_id}", pane_ref.slot.tag());
    let few = changes.len() <= FILES_SHOWN_AT_FIRST;
    let open = is_open(&pane_ref.diff_overrides, &key, few);
    let added: u32 = changes.iter().filter_map(|change| change.additions).sum();
    let removed: u32 = changes.iter().filter_map(|change| change.deletions).sum();
    let count = format!("{} changed", counted(changes.len(), "file"));
    let review = TurnReview::new(ctx.chat_id, turn_id, &changes);
    let state = pane_ref.state.clone();
    let review_button = h_flex()
        .id(SharedString::from(format!("diff-rev-{place}")))
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(palette.fill_soft)
        .border_1()
        .border_color(palette.hairline_strong)
        .cursor_pointer()
        .text_size(ui_px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text_primary)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            review.open(&state, window, cx);
        })
        .child("Review");
    let icon = Icon::new(AssetIcon::FileDiff).size(px(14.0));
    let header = h_flex()
        .id(SharedString::from(format!("diff-hdr-{place}")))
        .h(px(42.0))
        .px(px(12.0))
        .gap(px(8.0))
        .when(open, |header| {
            header.border_b_1().border_color(palette.hairline)
        })
        .child(icon.text_color(palette.text_secondary))
        .child(words(13.0, palette.text_primary, count).font_weight(FontWeight::MEDIUM))
        .child(
            fold_icon(open)
                .size(px(12.0))
                .text_color(palette.text_muted),
        )
        .child(div().flex_1())
        .when(added > 0 || removed > 0, |header| {
            header.child(change_counts(added, removed, palette))
        })
        .child(review_button);
    let header = folds(header, key, ctx.pane, palette, move |pane, key| {
        pane.diff_overrides.insert(key.to_owned(), !open);
    });
    let rows = open.then_some(changes).into_iter().flatten().enumerate();
    let rows = rows.map(|(at, change)| FileEditRow {
        change,
        place: format!("{place}-{at}"),
        chat_id: ctx.chat_id.map(str::to_owned),
        turn_id: turn_id.to_owned(),
        state: pane_ref.state.clone(),
        palette: *palette,
    });
    let cut = (open && more_files).then(|| {
        let text = "More files were changed. Only the first 32 are listed.";
        words(11.0, palette.text_muted, text)
            .px(px(12.0))
            .py(px(6.0))
    });
    let card = subcard_box(palette)
        .child(header)
        .children(rows)
        .children(cut);
    Some(card.into_any_element())
}

#[derive(IntoElement)]
struct FileEditRow {
    change: FileChangeProjection,
    place: String,
    chat_id: Option<String>,
    turn_id: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for FileEditRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (change, palette, place) = (self.change, self.palette, self.place);
        let (path, note) = changed_file_name(&change);
        let (path, note) = (path.to_owned(), note.map(|note| format!("· {note}")));
        let file = file_to_open(&change.resource);
        let state = self.state.read(cx);
        let root = file.as_ref().filter(|_| state.has_multiple_roots());
        let root = root.and_then(|file| state.root_display_name(&file.root_id));
        let root = root.map(str::to_owned);
        let (letter, color) = match change.operation {
            FileOperation::Created => ("A", palette.success),
            FileOperation::Updated => ("M", palette.accent),
            FileOperation::Deleted => ("D", palette.danger),
        };
        let row = h_flex()
            .id(SharedString::from(format!("fedit-{place}")))
            .h(px(30.0))
            .px(px(12.0))
            .gap(px(8.0))
            .child(render_file_icon(&path, 13.0, &palette))
            .child(words(11.0, color, letter).font_weight(FontWeight::BOLD))
            .children(file_badges(root, change.by_command, &palette))
            .child(
                words(12.0, palette.text_secondary, path)
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY),
            )
            .children(note.map(|note| words(11.5, palette.text_muted, note).flex_none()))
            .child(div().flex_1())
            .children(
                change
                    .additions
                    .map(|n| words(11.5, palette.success, format!("+{n}"))),
            )
            .children(
                change
                    .deletions
                    .map(|n| words(11.5, palette.danger, format!("−{n}"))),
            );
        let Some(file) = file else {
            let reason = match change.resource.named() {
                Some(_) => "This file no longer exists",
                None if is_outside_project(&change.resource) => {
                    "Sage opens only files inside the project"
                }
                None => "Sage cannot open this file",
            };
            return row.tooltip(move |window, cx| Tooltip::new(reason).build(window, cx));
        };
        let button = open_review_in_editor_button_for_turn(
            format!("fedit-open-{place}"),
            file.clone(),
            self.chat_id.clone(),
            self.turn_id.clone(),
            self.state.clone(),
        );
        row.cursor_pointer()
            .hover(move |row| row.bg(palette.row_hover))
            .on_click(move |_, window, cx| {
                let (chat, turn) = (self.chat_id.clone(), Some(self.turn_id.clone()));
                let file = file.clone();
                let width = f32::from(window.viewport_size().width);
                self.state.update(cx, |s, cx| {
                    s.enter_editor_review_for_file_in_chat_with_width(
                        chat,
                        turn,
                        file,
                        Some(width),
                        cx,
                    );
                });
            })
            .child(button)
    }
}
