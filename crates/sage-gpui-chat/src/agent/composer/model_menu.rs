//! Cascading Harness -> Model -> Effort selector:
//! 4 stacked harness tabs (`Claude | Codex | Antigravity | Pi`), `<Harness> · most used`,
//! `More models >` / `Older models >` / `Effort >`, and `Manage harnesses…`. Wide panes cascade
//! side-by-side flyouts; narrow panes drill in place inside one bounded card.

use gpui::{
    AnyElement, Div, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};
use sage_domain::harness::ModelOption;

use super::model_drill::{DRILL_CARD_MAX_H, DRILL_CARD_W, render_drill_body, render_effort_rows};
use super::model_flyouts::{
    ShownModels, card_shell, composer_bar_harnesses, render_harness_bar, render_more_models_card,
    render_older_models_card,
};
use super::model_menu_parts::{
    RowMark, cap_effort, model_menu_row, on_enter, opens_more, render_effort_bar,
    render_manage_bar, render_model_empty_state, text_when,
};
use super::popovers::ActivePopoverCtx;
use super::{ComposerView, ModelFlyout};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{picks, words};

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

fn most_model_rows(state: &WorkbenchState, open_harness_id: Option<&str>) -> usize {
    composer_bar_harnesses(&state.harnesses, &state.disabled_harnesses, open_harness_id)
        .iter()
        .map(|h| state.cached_models_for_harness(&h.id).len())
        .max()
        .map_or(1, |models| models.clamp(1, MOST_USED_CAP + 1))
}

pub(super) fn render_model_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (view, s, slot_tag) = (ctx.view, ctx.state, ctx.slot_tag);
    let harness_bar = render_harness_bar(ctx, palette, composer);

    let hid_cur = ctx.shown_harness_id.unwrap_or("");
    let selected_harness = s.harnesses.iter().find(|h| h.id == hid_cur);
    let models = s.cached_models_for_harness(hid_cur);
    let launched = ModelOption::launched(models, ctx.selected_model_id);
    let is_not_installed = selected_harness.is_some_and(|h| h.install_state == "notInstalled");
    let harness_full = selected_harness
        .map(|h| h.name.as_str())
        .unwrap_or("Harness");
    let effective_model_id = launched
        .map(|m| m.id.as_str())
        .or(ctx.selected_model_id)
        .filter(|_| ctx.is_chosen_harness);
    let close_flyout_on_hover = !ctx.narrow && view.flyout_from_hover;

    let mut ranked: Vec<&ModelOption> = if is_not_installed {
        Vec::new()
    } else {
        models.iter().collect()
    };
    ranked.sort_by_key(|m| {
        let is_starred = s.starred_models.contains(&format!("{hid_cur}:{}", m.id));
        (!m.is_default.unwrap_or(false), !is_starred)
    });
    let most_end = ranked.len().min(MOST_USED_CAP);
    let more_end = ranked.len().min(most_end + MORE_MODELS_CAP);
    let effort_levels = launched
        .filter(|_| !is_not_installed)
        .and_then(|m| m.effort_levels.clone())
        .unwrap_or_default();
    let shown = ShownModels {
        ctx,
        selected_id: effective_model_id,
        most: &ranked[..most_end],
        more: &ranked[most_end..more_end],
        older: &ranked[more_end..],
        effort_levels: &effort_levels,
    };
    let more_open = !shown.more.is_empty()
        && matches!(view.model_flyout, ModelFlyout::More | ModelFlyout::Older);
    let older_open = !shown.older.is_empty() && view.model_flyout == ModelFlyout::Older;

    let effort_px = if is_not_installed { EFFORT_PX } else { 0.0 };
    let mut models_sec = v_flex().p(px(6.0)).gap(px(1.0)).min_h(px(HEADING_PX
        + most_model_rows(s, ctx.shown_harness_id) as f32 * MODEL_ROW_PX
        + effort_px));
    if !is_not_installed {
        models_sec = models_sec.child(
            words(
                11.0,
                palette.text_dim,
                format!("{harness_full} · most used"),
            )
            .px(px(8.0))
            .h(px(26.0))
            .py(px(4.0)),
        );
    }
    if shown.most.is_empty() {
        let remote_host = s
            .active_host_id()
            .is_remote()
            .then(|| s.host_display_name(&s.active_host_id()));
        models_sec = models_sec.child(render_model_empty_state(
            selected_harness,
            s.is_fetching_models(hid_cur),
            slot_tag,
            (!ctx.is_chosen_harness).then_some(ctx.chat_key),
            remote_host.as_deref(),
            palette,
            composer,
        ));
    }
    let most = shown.rows("m-most", shown.most, MOST_USED_ORDER, palette, composer);
    models_sec = models_sec.children(most.into_iter().map(|row| {
        row.when(close_flyout_on_hover, |row| {
            row.on_hover(on_enter(composer, |c, cx| {
                c.set_model_flyout(ModelFlyout::None, false, cx);
            }))
        })
    }));
    if !shown.more.is_empty() {
        let more_id = format!("m-more-btn-{slot_tag}");
        let color = text_when(more_open, palette);
        let mark = RowMark::Dot.when(shown.has_selected(&ranked[most_end..]));
        models_sec = models_sec.child(
            model_menu_row(
                more_id,
                mark,
                "More models",
                color,
                MOST_USED_ORDER,
                palette,
            )
            .aria_expanded(more_open)
            .when(more_open, |d| d.bg(palette.row_selected))
            .when(!ctx.narrow, |d| {
                d.on_hover(on_enter(composer, |c, cx| {
                    if !matches!(c.model_flyout, ModelFlyout::More | ModelFlyout::Older) {
                        c.set_model_flyout(ModelFlyout::More, true, cx);
                    }
                }))
            })
            .on_click(picks(composer, |c, _, cx| {
                let is_open = matches!(c.model_flyout, ModelFlyout::More | ModelFlyout::Older);
                let next = if !c.flyout_from_hover && is_open {
                    ModelFlyout::None
                } else {
                    ModelFlyout::More
                };
                c.set_model_flyout(next, false, cx);
            }))
            .child(opens_more(palette)),
        );
    }

    let supports_effort = !effort_levels.is_empty();
    let effort_open = view.model_flyout == ModelFlyout::Effort && supports_effort;
    let effort_label = if supports_effort {
        ctx.selected_effort
            .filter(|e| !e.is_empty())
            .map(cap_effort)
            .unwrap_or_else(|| "Default".to_owned())
    } else {
        "Auto".to_owned()
    };

    let effort_sec = (!is_not_installed).then(|| {
        render_effort_bar(
            supports_effort,
            !ctx.narrow,
            effort_open,
            effort_label,
            slot_tag,
            palette,
            composer,
        )
    });
    let manage_sec = render_manage_bar(hid_cur, close_flyout_on_hover, slot_tag, palette, composer);

    let card = v_flex()
        .bg(palette.popover)
        .rounded(px(13.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let root = |card: Div| {
        card.child(harness_bar)
            .child(div().h(px(1.0)).bg(palette.hairline).mx(px(8.0)))
            .child(models_sec)
            .children(effort_sec)
            .child(manage_sec)
    };

    if ctx.narrow {
        let drill = render_drill_body(&shown, palette, composer);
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

    let beside = |card: Div, bottom: f32| div().pl(px(6.0)).pb(px(bottom)).child(card);
    let more_card =
        more_open.then(|| render_more_models_card(&shown, older_open, palette, composer));
    let older_card = older_open.then(|| render_older_models_card(&shown, palette, composer));
    let effort_card = effort_open.then(|| {
        let rows = render_effort_rows(&shown, palette, composer);
        card_shell(148.0, palette).p(px(5.0)).children(rows)
    });

    h_flex()
        .items_end()
        .child(root(card.w(px(384.0))))
        .children(more_card.map(|card| beside(card, 40.0)))
        .children(older_card.map(|card| beside(card, 24.0)))
        .children(effort_card.map(|card| beside(card, 36.0)))
        .into_any_element()
}
