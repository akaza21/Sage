//! Narrow-pane model picker: a single bounded card whose body drills in place
//! (`← Back · More models` → `← Back · Older models`, `← Back · Effort`) instead of stacking
//! flyout cards vertically off screen.

use gpui::{
    AnyElement, Div, Entity, IntoElement, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;

use super::model_flyouts::ShownModels;
use super::model_menu::{EFFORT_LEVELS_ORDER, MORE_ORDER};
use super::model_menu_parts::{RowMark, cap_effort, chosen_row, model_menu_row};
use super::{ComposerView, ModelFlyout};
use crate::theme::SagePalette;
use crate::ui::{MenuScroll, picks};

/// Narrow picker card bounds: compact width (clamped to the pane) and height.
pub(super) const DRILL_CARD_W: f32 = 320.0;
pub(super) const DRILL_CARD_MAX_H: f32 = 360.0;
const DRILL_LIST_MAX_H: f32 = 300.0;

/// Returns the drilled-in body for the active level, or `None` at the picker's root.
pub(super) fn render_drill_body(
    shown: &ShownModels<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Option<AnyElement> {
    let slot_tag = shown.ctx.slot_tag;
    let (title, back, list) = match shown.ctx.model_flyout {
        ModelFlyout::More if !shown.more.is_empty() => {
            let mut list = shown.rows("m-more", shown.more, MORE_ORDER, palette, composer);
            if !shown.older.is_empty() {
                let older = shown.older_entry(false, palette);
                list.push(older.on_click(picks(composer, |c, _, cx| {
                    cx.stop_propagation();
                    c.set_model_flyout(ModelFlyout::Older, false, cx);
                })));
            }
            ("More models", ModelFlyout::None, list)
        }
        ModelFlyout::Older if !shown.older.is_empty() => (
            "Older models",
            ModelFlyout::More,
            shown.rows("m-older", shown.older, MORE_ORDER, palette, composer),
        ),
        ModelFlyout::Effort if !shown.effort_levels.is_empty() => (
            "Effort",
            ModelFlyout::None,
            render_effort_rows(shown, palette, composer),
        ),
        _ => return None,
    };
    let scroll =
        MenuScroll::new(format!("m-drill-scroll-{slot_tag}"), px(DRILL_LIST_MAX_H)).children(list);
    Some(
        v_flex()
            .p(px(6.0))
            .gap(px(2.0))
            .child(render_back_header(title, back, slot_tag, palette, composer))
            .child(div().h(px(1.0)).bg(palette.hairline).mx(px(2.0)))
            .child(scroll)
            .into_any_element(),
    )
}

fn render_back_header(
    title: &'static str,
    back: ModelFlyout,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    crate::back_button::BackButton::new(
        format!("m-drill-back-{slot_tag}"),
        format!("Back · {title}"),
        *palette,
    )
    .max_w_px(DRILL_CARD_W - 24.0)
    .on_click(picks(composer, move |c, _, cx| {
        cx.stop_propagation();
        c.set_model_flyout(back, false, cx);
    }))
    .into_any_element()
}

/// Effort option rows (`Default` + each harness-listed level), shared by the wide `Effort`
/// flyout card and the narrow picker's in-place `Effort` drill-down.
pub(super) fn render_effort_rows(
    shown: &ShownModels<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Vec<Stateful<Div>> {
    let (slot_tag, chat_key) = (shown.ctx.slot_tag, shown.ctx.chat_key);
    let levels = shown.effort_levels.iter().map(Some);
    let rows = std::iter::once(None).chain(levels).map(|level| {
        let is_on = shown.ctx.selected_effort == level.map(String::as_str);
        let (id, label) = match level {
            None => (format!("m-eff-def-{slot_tag}"), "Default".to_owned()),
            Some(level) => (format!("m-eff-{slot_tag}-{level}"), cap_effort(level)),
        };
        let color = if is_on {
            palette.text_primary
        } else {
            palette.text_body
        };
        let check = format!("{id}-check");
        let (chat_key, level) = (chat_key.to_owned(), level.cloned());
        model_menu_row(
            id,
            RowMark::NoSlot,
            label,
            color,
            EFFORT_LEVELS_ORDER,
            palette,
        )
        .role(Role::MenuItemRadio)
        .aria_toggled(Toggled::from(is_on))
        .when(is_on, |row| chosen_row(row, check, palette))
        .on_click(picks(composer, move |c, _, cx| {
            c.commit_effort_selection(&chat_key, level.clone(), cx);
        }))
    });
    rows.collect()
}
