//! Cascading Harness -> Model -> Effort selector:
//! 4 stacked harness tabs (`Claude | Codex | Antigravity | Pi`), `<Harness> · most used`,
//! cascading `More models >` / `Older models >` / `Effort >`, and `Manage harnesses…`.

use std::collections::HashSet;

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::model_flyouts::{
    MoreModelsProps, cap_effort, render_effort_card, render_harness_bar, render_model_row,
    render_more_models_card, render_older_models_card,
};
use super::{ComposerView, ModelFlyout};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const MOST_USED_CAP: usize = 3;
const MORE_MODELS_CAP: usize = 4;

pub(super) struct ModelMenuProps<'a> {
    pub harnesses: &'a [HarnessDefinition],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub flyout: ModelFlyout,
    pub narrow: bool,
    pub slot_tag: &'a str,
}

pub(super) fn render_model_popover(
    props: &ModelMenuProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let slot_tag = props.slot_tag;

    let harness_bar = render_harness_bar(
        props.harnesses,
        props.selected_harness_id,
        slot_tag,
        palette,
        state,
        composer,
    );

    let hid_cur = props.selected_harness_id.unwrap_or("");
    let selected_harness = props.harnesses.iter().find(|h| h.id == hid_cur);
    let harness_full = selected_harness
        .map(|h| h.name.as_str())
        .unwrap_or("Harness");

    let mut ranked: Vec<&ModelOption> = props.models.iter().collect();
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
        .any(|m| props.selected_model_id == Some(m.id.as_str()));
    let in_older = older_models
        .iter()
        .any(|m| props.selected_model_id == Some(m.id.as_str()));
    let more_open =
        matches!(props.flyout, ModelFlyout::More | ModelFlyout::Older) && !more_models.is_empty();
    let older_open = props.flyout == ModelFlyout::Older && !older_models.is_empty();

    let mut models_sec = v_flex().p(px(6.0)).gap(px(1.0)).child(
        div()
            .px(px(8.0))
            .py(px(4.0))
            .text_size(px(11.0))
            .text_color(palette.text_dim)
            .child(format!("{harness_full} · most used")),
    );
    if most_used.is_empty() {
        let empty_msg = if props.models_loading {
            "Loading models…".to_owned()
        } else {
            selected_harness
                .and_then(|h| h.sign_in.as_ref())
                .map(|si| match (si.command.trim(), si.hint.trim()) {
                    ("", "") => "Harness uses its default model.".to_owned(),
                    (cmd, "") => format!("Run `{cmd}` to sign in."),
                    ("", hint) => hint.to_owned(),
                    (cmd, hint) => format!("Run `{cmd}`. {hint}"),
                })
                .unwrap_or_else(|| "Harness uses its default model.".to_owned())
        };
        models_sec = models_sec.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(12.0))
                .whitespace_normal()
                .text_color(palette.text_muted)
                .child(empty_msg),
        );
    } else {
        for (idx, m) in most_used.iter().enumerate() {
            models_sec = models_sec.child(render_model_row(
                format!("m-most-{slot_tag}-{idx}"),
                m,
                props.selected_model_id == Some(m.id.as_str()),
                true,
                palette,
                state,
                composer,
            ));
        }
    }
    if !more_models.is_empty() {
        let (hover_c, click_c) = (composer.clone(), composer.clone());
        models_sec = models_sec.child(
            h_flex()
                .id(SharedString::from(format!("m-more-btn-{slot_tag}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(more_open, |d| d.bg(palette.row_selected))
                .hover(move |s| s.bg(hover))
                .on_hover(move |&entered, _, cx| {
                    if entered {
                        hover_c.update(cx, |c, cx| {
                            if !matches!(c.model_flyout, ModelFlyout::More | ModelFlyout::Older) {
                                c.set_model_flyout(ModelFlyout::More, true, cx);
                            }
                        });
                    }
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

    let effort_levels: Vec<String> = ModelOption::launched(props.models, props.selected_model_id)
        .and_then(|m| m.effort_levels.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or_default();
    let supports_effort = !effort_levels.is_empty();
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

    let (eff_hover_c, eff_click_c) = (composer.clone(), composer.clone());
    let effort_sec = div()
        .p(px(6.0))
        .border_t_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .id(SharedString::from(format!("m-effort-row-{slot_tag}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .when(effort_open, |d| d.bg(palette.row_selected))
                .when(supports_effort, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_hover(move |&entered, _, cx| {
                            if entered {
                                eff_hover_c.update(cx, |c, cx| {
                                    c.set_model_flyout(ModelFlyout::Effort, true, cx)
                                });
                            }
                        })
                        .on_click(move |_, _, cx| {
                            eff_click_c.update(cx, |c, cx| {
                                let next = if !c.flyout_from_hover
                                    && c.model_flyout == ModelFlyout::Effort
                                {
                                    ModelFlyout::None
                                } else {
                                    ModelFlyout::Effort
                                };
                                c.set_model_flyout(next, false, cx);
                            });
                        })
                })
                .child(div().w(px(14.0)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(if supports_effort {
                            palette.text_primary
                        } else {
                            palette.text_dim
                        })
                        .child("Effort"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(effort_label),
                )
                .when(supports_effort, |d| {
                    d.child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(12.0))
                            .text_color(palette.text_dim),
                    )
                }),
        );

    let (manage_st, manage_c, refresh_st, close_fly_c) = (
        state.clone(),
        composer.clone(),
        state.clone(),
        composer.clone(),
    );
    let manage_sec = h_flex()
        .id(SharedString::from(format!("m-manage-bar-{slot_tag}")))
        .p(px(6.0))
        .gap(px(4.0))
        .items_center()
        .border_t_1()
        .border_color(palette.hairline)
        .on_hover(move |&entered, _, cx| {
            if entered {
                close_fly_c.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
            }
        })
        .child(
            h_flex()
                .id(SharedString::from(format!("m-manage-{slot_tag}")))
                .flex_1()
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    manage_c.update(cx, |c, cx| c.close_popover_silent(cx));
                    manage_st.update(cx, |s, cx| s.open_settings(cx));
                })
                .child(div().w(px(14.0)).flex_shrink_0())
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Manage harnesses…"),
                ),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("m-refresh-{slot_tag}")))
                .size(px(26.0))
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    refresh_st.update(cx, |s, cx| {
                        s.runtime.spawn_harness_discovery();
                        if let Some(hid) = s.selected_harness_id.clone() {
                            s.request_harness_models_async(hid, cx);
                        }
                        s.push_toast("Refreshing harnesses…", false);
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(AssetIcon::RefreshCw)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                ),
        );

    let main_card = v_flex()
        .w(px(276.0))
        .bg(palette.popover)
        .rounded(px(13.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(harness_bar)
        .child(div().h(px(1.0)).bg(palette.hairline).mx(px(8.0)))
        .child(models_sec)
        .child(effort_sec)
        .child(manage_sec);

    let more_card = more_open.then(|| {
        render_more_models_card(
            &MoreModelsProps {
                more_models,
                older_models,
                selected_model_id: props.selected_model_id,
                older_open,
                in_older,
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
            props.selected_model_id,
            slot_tag,
            palette,
            state,
            composer,
        )
    });
    let effort_card = effort_open.then(|| {
        render_effort_card(
            &effort_levels,
            props.selected_effort,
            slot_tag,
            palette,
            state,
            composer,
        )
    });

    if props.narrow {
        return v_flex()
            .gap(px(6.0))
            .items_start()
            .when_some(older_card, |d, c| d.child(c))
            .when_some(more_card, |d, c| d.child(c))
            .when_some(effort_card, |d, c| d.child(c))
            .child(main_card)
            .into_any_element();
    }

    h_flex()
        .items_end()
        .child(main_card)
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
