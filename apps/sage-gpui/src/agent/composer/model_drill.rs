//! Narrow-pane model picker: a single bounded card whose body drills in place
//! (`← Back · More models` → `← Back · Older models`, `← Back · Effort`) instead of stacking
//! flyout cards vertically off screen.

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::ModelOption;

use super::model_flyouts::{ModelRowProps, render_model_row};
use super::model_menu::MORE_ORDER;
use super::model_menu_parts::render_effort_rows;
use super::{ComposerView, ModelFlyout};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, MenuScroll};

/// Narrow picker card bounds: compact width (clamped to the pane) and height.
pub(super) const DRILL_CARD_W: f32 = 320.0;
pub(super) const DRILL_CARD_MAX_H: f32 = 360.0;
const DRILL_LIST_MAX_H: f32 = 300.0;

pub(super) struct DrillProps<'a> {
    pub flyout: ModelFlyout,
    pub more_models: &'a [&'a ModelOption],
    pub older_models: &'a [&'a ModelOption],
    pub effort_levels: &'a [String],
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub in_older: bool,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
}

/// Returns the drilled-in body for the active level, or `None` at the picker's root.
pub(super) fn render_drill_body(
    props: &DrillProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Option<AnyElement> {
    let slot_tag = props.slot_tag;
    let rows = |prefix: &str, models: &[&ModelOption]| -> Vec<AnyElement> {
        models
            .iter()
            .enumerate()
            .map(|(j, m)| {
                render_model_row(
                    ModelRowProps {
                        id: format!("{prefix}-{slot_tag}-{j}"),
                        model: m,
                        selected: props.selected_model_id == Some(m.id.as_str()),
                        close_flyout_on_hover: false,
                        order: MORE_ORDER,
                        chat_key: props.chat_key,
                    },
                    palette,
                    state,
                    composer,
                )
                .into_any_element()
            })
            .collect()
    };
    let (title, back, list): (&str, ModelFlyout, Vec<AnyElement>) = match props.flyout {
        ModelFlyout::More if !props.more_models.is_empty() => {
            let mut list = rows("m-more", props.more_models);
            if !props.older_models.is_empty() {
                list.push(render_older_entry(props, palette, composer));
            }
            ("More models", ModelFlyout::None, list)
        }
        ModelFlyout::Older if !props.older_models.is_empty() => (
            "Older models",
            ModelFlyout::More,
            rows("m-older", props.older_models),
        ),
        ModelFlyout::Effort if !props.effort_levels.is_empty() => (
            "Effort",
            ModelFlyout::None,
            render_effort_rows(
                props.effort_levels,
                props.selected_effort,
                props.chat_key,
                slot_tag,
                palette,
                composer,
            ),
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
    let comp = composer.clone();
    crate::back_button::BackButton::new(
        format!("m-drill-back-{slot_tag}"),
        format!("Back · {title}"),
        *palette,
    )
    .max_w_px(DRILL_CARD_W - 24.0)
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        comp.update(cx, |c, cx| c.set_model_flyout(back, false, cx));
    })
    .into_any_element()
}

fn render_older_entry(
    props: &DrillProps<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let id = format!("m-older-btn-{}", props.slot_tag);
    let dbg = id.clone();
    let comp = composer.clone();
    crate::popover::popover_menu_row_shell(SharedString::from(id), palette)
        .debug_selector(move || dbg.clone())
        .rounded(px(8.0))
        .menu_stop("Older models", palette)
        .tab_index(MORE_ORDER)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            comp.update(cx, |c, cx| {
                c.set_model_flyout(ModelFlyout::Older, false, cx)
            });
        })
        .child(
            h_flex()
                .w(px(14.0))
                .justify_center()
                .flex_shrink_0()
                .when(props.in_older, |d| {
                    d.child(div().size(px(5.0)).rounded_full().bg(palette.accent))
                }),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(12.5))
                .text_color(palette.text_body)
                .child("Older models"),
        )
        .child(
            Icon::new(IconName::ChevronRight)
                .size(px(12.0))
                .text_color(palette.text_dim),
        )
        .into_any_element()
}
