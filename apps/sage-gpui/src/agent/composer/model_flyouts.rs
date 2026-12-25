//! Cascading flyout cards (`More models`, `Older models`, `Effort`) for `model_menu.rs`.

use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, MouseButton, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};

use super::model_menu::{MORE_ORDER, OLDER_ORDER};
use super::model_menu_parts::{
    RowMark, chosen_row, menu_row_hover, model_menu_row, on_enter, opens_more,
};
use super::popovers::ActivePopoverCtx;
use super::{ComposerView, ModelFlyout};
use crate::agent::brand_color;
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::{KeyboardStop as _, MenuScroll, picks};

pub fn composer_bar_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
    selected_harness_id: Option<&str>,
) -> Vec<&'a HarnessDefinition> {
    let mut ordered: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| {
            if disabled_harnesses.iter().any(|id| id == &h.id) {
                return false;
            }
            matches!(
                h.id.as_str(),
                "claude-code" | "codex" | "antigravity" | "pi"
            ) || h.install_state == "available"
                || selected_harness_id == Some(h.id.as_str())
        })
        .collect();
    ordered.sort_by_key(|h| match h.brand {
        Some(HarnessBrand::Claude) => 0,
        Some(HarnessBrand::Codex) => 1,
        Some(HarnessBrand::Antigravity) => 2,
        Some(HarnessBrand::Pi) => 3,
        Some(HarnessBrand::OpenCode) => 4,
        None => 5,
    });
    ordered
}

pub(super) fn render_harness_bar(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Stateful<Div> {
    let (slot_tag, selected) = (ctx.slot_tag, ctx.selected_harness_id);
    let hover = menu_row_hover(palette);
    let ordered = composer_bar_harnesses(ctx.harnesses, ctx.disabled_harnesses, selected);
    let scrollable = ordered.len() > 5;

    let mut bar = h_flex()
        .id(SharedString::from(format!("h-bar-{slot_tag}")))
        .w_full()
        .overflow_x_scroll()
        .px(px(6.0))
        .pt(px(6.0))
        .pb(px(6.0))
        .gap(px(2.0));
    for h in ordered {
        let is_sel = selected == Some(h.id.as_str());
        let is_avail = h.install_state == "available";
        let short = match h.id.as_str() {
            "claude-code" => "Claude",
            "codex" => "Codex",
            "antigravity" => "Antigravity",
            "pi" => "Pi",
            "opencode" => "OpenCode",
            "oh-my-pi" => "Oh My Pi",
            "cursor-agent" => "Cursor",
            "gemini-cli" => "Gemini",
            _ => h.name.split_whitespace().next().unwrap_or(&h.name),
        };
        let id = h.id.clone();
        let dot = if is_avail {
            brand_color(h.brand, palette)
        } else {
            palette.text_dim
        };
        bar = bar.child(
            v_flex()
                .id(SharedString::from(format!("h-tab-{slot_tag}-{}", h.id)))
                .debug_selector(|| format!("h-tab-{slot_tag}-{}", h.id))
                .when(!scrollable, |d| d.flex_1().min_w(px(64.0)))
                .when(scrollable, |d| d.flex_shrink_0().min_w(px(68.0)))
                .h(px(46.0))
                .px(px(6.0))
                .gap(px(3.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .role(Role::Tab)
                .aria_label(h.name.clone())
                .aria_selected(is_sel)
                .keyboard_stop(palette)
                .when(is_sel, |d| d.bg(palette.row_selected))
                .when(!is_avail, |d| d.opacity(0.55))
                .hover(move |s| s.bg(hover))
                .on_click(picks(composer, move |c, _, cx| {
                    c.preview_harness_tab(id.clone(), cx);
                }))
                .child(harness_mark_tinted(
                    &sage_ui_model::HarnessMark::from_harness(
                        h.brand,
                        &h.name,
                        h.binding_id.as_deref().or(Some(h.id.as_str())),
                    ),
                    15.0,
                    dot,
                    palette,
                ))
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(px(10.5))
                        .when(is_sel, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(if is_sel {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        })
                        .child(short.to_owned()),
                ),
        );
    }
    bar
}

fn fmt_window_hint(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

pub(super) fn card_shell(width: f32, palette: &SagePalette) -> Div {
    v_flex()
        .w(px(width))
        .p(px(6.0))
        .gap(px(1.0))
        .bg(palette.popover)
        .rounded(px(12.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) struct ShownModels<'a> {
    pub ctx: &'a ActivePopoverCtx<'a>,
    pub selected_id: Option<&'a str>,
    pub most: &'a [&'a ModelOption],
    pub more: &'a [&'a ModelOption],
    pub older: &'a [&'a ModelOption],
    pub effort_levels: &'a [String],
}

impl ShownModels<'_> {
    pub(super) fn has_selected(&self, models: &[&ModelOption]) -> bool {
        let selected = self.selected_id;
        models.iter().any(|m| selected == Some(m.id.as_str()))
    }

    pub(super) fn rows(
        &self,
        prefix: &str,
        models: &[&ModelOption],
        order: isize,
        palette: &SagePalette,
        composer: &Entity<ComposerView>,
    ) -> Vec<Stateful<Div>> {
        let slot_tag = self.ctx.slot_tag;
        let rows = models.iter().enumerate();
        rows.map(|(at, model)| {
            let id = format!("{prefix}-{slot_tag}-{at}");
            let is_selected = self.has_selected(&[model]);
            let color = if is_selected {
                palette.text_primary
            } else {
                palette.text_body
            };
            let check = format!("{id}-check");
            let (chat_key, model_id) = (self.ctx.chat_key.to_owned(), model.id.clone());
            model_menu_row(
                id,
                RowMark::Model,
                model.name.clone(),
                color,
                order,
                palette,
            )
            .role(Role::MenuItemRadio)
            .aria_toggled(Toggled::from(is_selected))
            .on_click(picks(composer, move |c, window, cx| {
                c.commit_model_selection(&chat_key, model_id.clone(), window, cx);
            }))
            .when_some(model.context_window, |row, tokens| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(palette.text_dim)
                        .child(fmt_window_hint(tokens)),
                )
            })
            .when(is_selected, |row| chosen_row(row, check, palette))
        })
        .collect()
    }

    pub(super) fn older_entry(&self, is_open: bool, palette: &SagePalette) -> Stateful<Div> {
        let color = if is_open {
            palette.text_primary
        } else {
            palette.text_body
        };
        let id = format!("m-older-btn-{}", self.ctx.slot_tag);
        let mark = RowMark::Dot.when(self.has_selected(self.older));
        model_menu_row(id, mark, "Older models", color, MORE_ORDER, palette)
            .aria_expanded(is_open)
            .when(is_open, |row| row.bg(palette.row_selected))
            .child(opens_more(palette))
    }
}

pub(super) fn render_more_models_card(
    shown: &ShownModels<'_>,
    older_open: bool,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Div {
    let slot_tag = shown.ctx.slot_tag;
    let rows = shown.rows("m-more", shown.more, MORE_ORDER, palette, composer);
    let rows = rows.into_iter().enumerate().map(|(at, row)| {
        div()
            .id(SharedString::from(format!("m-more-wrap-{slot_tag}-{at}")))
            .on_hover(on_enter(composer, |c, cx| {
                if c.model_flyout == ModelFlyout::Older {
                    c.set_model_flyout(ModelFlyout::More, true, cx);
                }
            }))
            .child(row)
    });
    let older = (!shown.older.is_empty()).then(|| {
        shown
            .older_entry(older_open, palette)
            .on_hover(on_enter(composer, |c, cx| {
                c.set_model_flyout(ModelFlyout::Older, true, cx);
            }))
            .on_click(picks(composer, |c, _, cx| {
                let next = if !c.flyout_from_hover && c.model_flyout == ModelFlyout::Older {
                    ModelFlyout::More
                } else {
                    ModelFlyout::Older
                };
                c.set_model_flyout(next, false, cx);
            }))
    });
    card_shell(196.0, palette).children(rows).children(older)
}

pub(super) fn render_older_models_card(
    shown: &ShownModels<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Div {
    let id = format!("m-older-scroll-{}", shown.ctx.slot_tag);
    let rows = shown.rows("m-older", shown.older, OLDER_ORDER, palette, composer);
    let list = MenuScroll::new(id, px(210.0)).children(rows);
    card_shell(192.0, palette).child(list)
}
