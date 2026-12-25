//! Cascading Harness -> Model -> Effort selector:
//! 4 stacked harness tabs (`Claude | Codex | Antigravity | Pi`), `<Harness> · most used`,
//! `More models >` / `Older models >` / `Effort >`, and `Manage harnesses…`. Wide panes cascade
//! side-by-side flyouts; narrow panes drill in place inside one bounded card.

use std::collections::HashSet;

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::model_drill::{DRILL_CARD_MAX_H, DRILL_CARD_W, DrillProps, render_drill_body};
use super::model_flyouts::{
    HarnessBarProps, ModelRowProps, MoreModelsProps, cap_effort, composer_bar_harnesses,
    render_harness_bar, render_model_row, render_more_models_card, render_older_models_card,
};
use super::model_menu_parts::{
    render_effort_bar, render_effort_card, render_effort_rows, render_manage_bar,
    render_model_empty_state,
};
use super::{ComposerView, ModelFlyout};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

const MOST_USED_CAP: usize = 3;
const MORE_MODELS_CAP: usize = 4;
pub(super) const MOST_USED_ORDER: isize = 0;
pub(super) const MORE_ORDER: isize = 1;
pub(super) const OLDER_ORDER: isize = 2;
pub(super) const EFFORT_ORDER: isize = 3;
pub(super) const EFFORT_LEVELS_ORDER: isize = 4;
pub(super) const MANAGE_ORDER: isize = 5;
const HEADING_PX: f32 = 38.0;
const MODEL_ROW_PX: f32 = 31.0;
const EFFORT_PX: f32 = 43.0;

pub(super) struct ModelMenuProps<'a> {
    pub harnesses: &'a [HarnessDefinition],
    pub disabled_harnesses: &'a [String],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub most_rows: usize,
    pub is_chosen_harness: bool,
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub flyout: ModelFlyout,
    pub flyout_from_hover: bool,
    pub narrow: bool,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
}

pub(super) fn most_model_rows(state: &WorkbenchState, open_harness_id: Option<&str>) -> usize {
    composer_bar_harnesses(&state.harnesses, &state.disabled_harnesses, open_harness_id)
        .iter()
        .map(|h| state.cached_models_for_harness(&h.id).len())
        .max()
        .map_or(1, |models| models.clamp(1, MOST_USED_CAP + 1))
}

pub(super) fn render_model_popover(
    props: &ModelMenuProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = props.slot_tag;

    let harness_bar = render_harness_bar(
        &HarnessBarProps {
            harnesses: props.harnesses,
            disabled_harnesses: props.disabled_harnesses,
            selected_harness_id: props.selected_harness_id,
            slot_tag,
        },
        palette,
        state,
        composer,
    );

    let hid_cur = props.selected_harness_id.unwrap_or("");
    let selected_harness = props.harnesses.iter().find(|h| h.id == hid_cur);
    let is_not_installed = selected_harness.is_some_and(|h| h.install_state == "notInstalled");
    let harness_full = selected_harness
        .map(|h| h.name.as_str())
        .unwrap_or("Harness");
    let effective_model_id = ModelOption::launched(props.models, props.selected_model_id)
        .map(|m| m.id.as_str())
        .or(props.selected_model_id)
        .filter(|_| props.is_chosen_harness);
    let close_flyout_on_hover = !props.narrow && props.flyout_from_hover;

    let mut ranked: Vec<&ModelOption> = if is_not_installed {
        Vec::new()
    } else {
        props.models.iter().collect()
    };
    ranked.sort_by_key(|m| {
        let is_starred = props
            .starred_models
            .contains(&format!("{hid_cur}:{}", m.id));
        (!m.is_default.unwrap_or(false), !is_starred)
    });
    let most_end = ranked.len().min(MOST_USED_CAP);
    let more_end = ranked.len().min(most_end + MORE_MODELS_CAP);
    let (most_used, more_models, older_models) = (
        &ranked[..most_end],
        &ranked[most_end..more_end],
        &ranked[more_end..],
    );

    let in_more = more_models
        .iter()
        .chain(older_models.iter())
        .any(|m| effective_model_id == Some(m.id.as_str()));
    let in_older = older_models
        .iter()
        .any(|m| effective_model_id == Some(m.id.as_str()));
    let more_open = !is_not_installed
        && matches!(props.flyout, ModelFlyout::More | ModelFlyout::Older)
        && !more_models.is_empty();
    let older_open =
        !is_not_installed && props.flyout == ModelFlyout::Older && !older_models.is_empty();

    let effort_px = if is_not_installed { EFFORT_PX } else { 0.0 };
    let mut models_sec = v_flex().p(px(6.0)).gap(px(1.0)).min_h(px(HEADING_PX
        + props.most_rows as f32 * MODEL_ROW_PX
        + effort_px));
    if !is_not_installed {
        models_sec = models_sec.child(
            div()
                .px(px(8.0))
                .h(px(26.0))
                .py(px(4.0))
                .text_size(px(11.0))
                .text_color(palette.text_dim)
                .child(format!("{harness_full} · most used")),
        );
    }
    if is_not_installed || most_used.is_empty() {
        models_sec = models_sec.child(render_model_empty_state(
            selected_harness,
            props.models_loading,
            slot_tag,
            (!props.is_chosen_harness).then_some(props.chat_key),
            palette,
            state,
            composer,
        ));
    } else {
        for (idx, m) in most_used.iter().enumerate() {
            models_sec = models_sec.child(render_model_row(
                ModelRowProps {
                    id: format!("m-most-{slot_tag}-{idx}"),
                    model: m,
                    selected: effective_model_id == Some(m.id.as_str()),
                    close_flyout_on_hover,
                    order: MOST_USED_ORDER,
                    chat_key: props.chat_key,
                },
                palette,
                state,
                composer,
            ));
        }
    }
    if !more_models.is_empty() {
        let (hover_c, click_c) = (composer.clone(), composer.clone());
        let more_id = format!("m-more-btn-{slot_tag}");
        let more_dbg = more_id.clone();
        models_sec = models_sec.child(
            crate::popover::popover_menu_row_shell(SharedString::from(more_id), palette)
                .debug_selector(move || more_dbg.clone())
                .rounded(px(8.0))
                .menu_stop("More models", palette)
                .aria_expanded(more_open)
                .when(more_open, |d| d.bg(palette.row_selected))
                .when(!props.narrow, |d| {
                    d.on_hover(move |&entered, _, cx| {
                        if entered {
                            hover_c.update(cx, |c, cx| {
                                if !matches!(c.model_flyout, ModelFlyout::More | ModelFlyout::Older)
                                {
                                    c.set_model_flyout(ModelFlyout::More, true, cx);
                                }
                            });
                        }
                    })
                })
                .on_click(move |_, _, cx| {
                    click_c.update(cx, |c, cx| {
                        let next = if !c.flyout_from_hover
                            && matches!(c.model_flyout, ModelFlyout::More | ModelFlyout::Older)
                        {
                            ModelFlyout::None
                        } else {
                            ModelFlyout::More
                        };
                        c.set_model_flyout(next, false, cx);
                    });
                })
                .child(
                    h_flex()
                        .w(px(14.0))
                        .justify_center()
                        .flex_shrink_0()
                        .when(in_more, |d| {
                            d.child(div().size(px(5.0)).rounded_full().bg(palette.accent))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(if more_open {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child("More models"),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.0))
                        .text_color(palette.text_dim),
                ),
        );
    }

    let effort_levels: Vec<String> = if is_not_installed {
        Vec::new()
    } else {
        ModelOption::launched(props.models, props.selected_model_id)
            .and_then(|m| m.effort_levels.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_default()
    };
    let supports_effort = !is_not_installed && !effort_levels.is_empty();
    let effort_open = props.flyout == ModelFlyout::Effort && supports_effort;
    let effort_label = if supports_effort {
        props
            .selected_effort
            .filter(|e| !e.is_empty())
            .map(cap_effort)
            .unwrap_or_else(|| "Default".to_owned())
    } else {
        "Auto".to_owned()
    };

    let effort_sec = (!is_not_installed).then(|| {
        render_effort_bar(
            supports_effort,
            !props.narrow,
            effort_open,
            effort_label,
            slot_tag,
            palette,
            composer,
        )
    });
    let manage_sec = render_manage_bar(
        hid_cur,
        close_flyout_on_hover,
        slot_tag,
        palette,
        state,
        composer,
    );

    let card = v_flex()
        .bg(palette.popover)
        .rounded(px(13.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let root = |card: gpui::Div| {
        card.child(harness_bar)
            .child(div().h(px(1.0)).bg(palette.hairline).mx(px(8.0)))
            .child(models_sec)
            .when_some(effort_sec, |d, sec| d.child(sec))
            .child(manage_sec)
    };

    if props.narrow {
        let drill = render_drill_body(
            &DrillProps {
                flyout: props.flyout,
                more_models,
                older_models,
                effort_levels: &effort_levels,
                selected_model_id: effective_model_id,
                selected_effort: props.selected_effort,
                in_older,
                chat_key: props.chat_key,
                slot_tag,
            },
            palette,
            state,
            composer,
        );
        let dbg = format!("m-picker-card-{slot_tag}");
        let card = card
            .debug_selector(move || dbg.clone())
            .w(px(DRILL_CARD_W))
            .max_w_full()
            .max_h(px(DRILL_CARD_MAX_H));
        return match drill {
            Some(body) => card.child(body),
            None => root(card),
        }
        .into_any_element();
    }

    let more_card = more_open.then(|| {
        render_more_models_card(
            &MoreModelsProps {
                more_models,
                older_models,
                selected_model_id: effective_model_id,
                older_open,
                in_older,
                chat_key: props.chat_key,
                slot_tag,
            },
            palette,
            state,
            composer,
        )
    });
    let older_card = older_open.then(|| {
        render_older_models_card(
            older_models,
            effective_model_id,
            props.chat_key,
            slot_tag,
            palette,
            state,
            composer,
        )
    });
    let effort_card = effort_open.then(|| {
        let rows = render_effort_rows(
            &effort_levels,
            props.selected_effort,
            props.chat_key,
            slot_tag,
            palette,
            composer,
        );
        render_effort_card(rows, palette)
    });

    h_flex()
        .items_end()
        .child(root(card.w(px(384.0))))
        .when_some(more_card, |d, c| {
            d.child(div().pl(px(6.0)).pb(px(40.0)).child(c))
        })
        .when_some(older_card, |d, c| {
            d.child(div().pl(px(6.0)).pb(px(24.0)).child(c))
        })
        .when_some(effort_card, |d, c| {
            d.child(div().pl(px(6.0)).pb(px(36.0)).child(c))
        })
        .into_any_element()
}
