//! Narrow-pane model picker: a single bounded card whose body drills in place
//! (`← Back · More models` → `← Back · Older models`, `← Back · Effort`) instead of stacking
//! flyout cards vertically off screen.

use gpui::{
    AnyElement, Div, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;
use sage_domain::harness::ModelOption;

use super::model_flyouts::{ModelRowProps, render_model_row};
use super::model_menu_parts::{RowMark, cap_effort, chosen_row, model_menu_row, opens_more};
use super::{ComposerView, ModelFlyout};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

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
    let scroll = v_flex()
        .id(SharedString::from(format!("m-drill-scroll-{slot_tag}")))
        .max_h(px(DRILL_LIST_MAX_H))
        .gap(px(1.0))
        .overflow_y_scrollbar()
        .children(list);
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
    let mark = RowMark::Dot.when(props.in_older);
    let comp = composer.clone();
    model_menu_row(id, mark, "Older models", palette.text_body, palette)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            comp.update(cx, |c, cx| {
                c.set_model_flyout(ModelFlyout::Older, false, cx)
            });
        })
        .child(opens_more(palette))
        .into_any_element()
}

/// Effort option rows (`Default` + each harness-listed level), shared by the wide `Effort`
/// flyout card and the narrow picker's in-place `Effort` drill-down.
pub(super) fn render_effort_rows(
    effort_levels: &[String],
    selected_effort: Option<&str>,
    chat_key: &str,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Vec<AnyElement> {
    let mut rows = Vec::with_capacity(effort_levels.len() + 1);
    for opt in std::iter::once(None).chain(effort_levels.iter().map(Some)) {
        let on = selected_effort == opt.map(String::as_str);
        let id = opt.map_or_else(
            || format!("m-eff-def-{slot_tag}"),
            |lv| format!("m-eff-{slot_tag}-{lv}"),
        );
        let label = opt.map_or_else(|| "Default".to_owned(), |lv| cap_effort(lv));
        let (comp, next_eff, ckey) = (composer.clone(), opt.cloned(), chat_key.to_owned());
        let color = if on {
            palette.text_primary
        } else {
            palette.text_body
        };
        let check = format!("{id}-check");
        rows.push(
            model_menu_row(id, RowMark::NoSlot, label, color, palette)
                .when(on, |row| chosen_row(row, check, palette))
                .on_click(move |_, _, cx| {
                    comp.update(cx, |c, cx| {
                        c.commit_effort_selection(&ckey, next_eff.clone(), cx)
                    });
                })
                .into_any_element(),
        );
    }
    rows
}

pub(super) fn render_effort_card(rows: Vec<AnyElement>, palette: &SagePalette) -> Div {
    v_flex()
        .w(px(148.0))
        .p(px(5.0))
        .gap(px(1.0))
        .bg(palette.popover)
        .rounded(px(12.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(rows)
}
