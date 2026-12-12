//! Harness-first Model popover (`C04`) and Context breakdown popover (`C06`).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};

use super::ComposerView;
use super::popovers::{popover_shell, section_head};
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct ContextUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub attached_tokens: u64,
    pub window_tokens: Option<u64>,
}

impl ContextUsage {
    pub(super) fn used(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.attached_tokens)
    }

    pub(super) fn pct(&self) -> Option<u32> {
        let cap = self.window_tokens.filter(|&w| w > 0)?;
        Some(((self.used().min(cap) * 100) / cap) as u32)
    }
}

pub(super) struct ModelMenuProps<'a> {
    pub harnesses: &'a [HarnessDefinition],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub selected_model_id: Option<&'a str>,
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
    let mut strip = h_flex()
        .gap(px(3.0))
        .pb(px(6.0))
        .mb(px(4.0))
        .border_b_1()
        .border_color(palette.hairline);

    let mut ordered: Vec<&HarnessDefinition> = props.harnesses.iter().collect();
    ordered.sort_by_key(|h| {
        let avail_rank = if h.install_state == "available" { 0 } else { 1 };
        let brand_rank = match h.brand {
            Some(HarnessBrand::Claude) => 0,
            Some(HarnessBrand::Codex) => 1,
            Some(HarnessBrand::Antigravity) => 2,
            Some(HarnessBrand::Pi) => 3,
            Some(HarnessBrand::OpenCode) => 4,
            None => 5,
        };
        (avail_rank, brand_rank)
    });

    for h in ordered.into_iter().take(6) {
        let is_sel = props.selected_harness_id == Some(h.id.as_str());
        let is_avail = h.install_state == "available";
        let short = h
            .name
            .split_whitespace()
            .next()
            .unwrap_or(&h.name)
            .to_owned();
        let st = state.clone();
        let hid = h.id.clone();
        let dot = if is_avail {
            brand_color(h.brand, palette)
        } else {
            palette.text_dim
        };
        let fg = if is_sel {
            palette.text_primary
        } else if is_avail {
            palette.text_secondary
        } else {
            palette.text_dim
        };
        strip = strip.child(
            v_flex()
                .id(SharedString::from(format!("h-tab-{slot_tag}-{}", h.id)))
                .flex_1()
                .h(px(46.0))
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(palette.row_selected))
                .when(!is_avail, |d| d.opacity(0.6))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        let next = s.runtime.models_for_harness(&hid);
                        s.selected_harness_id = Some(hid.clone());
                        s.selected_model_id =
                            ModelOption::launched(&next, None).map(|m| m.id.clone());
                        cx.notify();
                    });
                })
                .child(harness_brand_icon(h.brand, 15.0, dot))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(fg)
                        .truncate()
                        .child(short),
                ),
        );
    }

    let mut box_el = popover_shell(palette)
        .w(px(276.0))
        .child(strip)
        .child(section_head("Models", palette));

    if props.models.is_empty() {
        box_el = box_el.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .text_xs()
                .text_color(palette.text_muted)
                .child("Harness chooses its default model."),
        );
    } else {
        for m in props.models.iter().take(10) {
            let is_sel = props.selected_model_id == Some(m.id.as_str());
            let st = state.clone();
            let comp = composer.clone();
            let mid = m.id.clone();
            box_el = box_el.child(
                h_flex()
                    .id(SharedString::from(format!("m-opt-{slot_tag}-{}", m.id)))
                    .h(px(30.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(palette.fill_soft))
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, _, cx| {
                        st.update(cx, |s, cx| {
                            s.selected_model_id = Some(mid.clone());
                            cx.notify();
                        });
                        comp.update(cx, |c, cx| c.close_popover(cx));
                    })
                    .child(div().w(px(14.0)).when(is_sel, |d| {
                        d.child(
                            Icon::new(IconName::Check)
                                .size(px(12.0))
                                .text_color(palette.accent),
                        )
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(palette.text_primary)
                            .child(m.name.clone()),
                    ),
            );
        }
    }

    let manage_st = state.clone();
    let manage_c = composer.clone();
    box_el
        .child(
            div()
                .h(px(1.0))
                .mx(px(8.0))
                .my(px(4.0))
                .bg(palette.hairline),
        )
        .child(
            div()
                .px(px(10.0))
                .py(px(4.0))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child("Model parameters managed by harness"),
        )
        .child(
            div()
                .h(px(1.0))
                .mx(px(8.0))
                .my(px(4.0))
                .bg(palette.hairline),
        )
        .child(
            div()
                .id(SharedString::from(format!("m-manage-{slot_tag}")))
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .on_click(move |_, _, cx| {
                    manage_st.update(cx, |s, cx| s.open_settings(cx));
                    manage_c.update(cx, |c, cx| c.close_popover(cx));
                })
                .child("Manage harnesses…"),
        )
        .into_any_element()
}

pub(super) fn render_context_popover(usage: &ContextUsage, palette: &SagePalette) -> AnyElement {
    let used = usage.used();
    let mut rows = vec![
        ("Input tokens", usage.input_tokens, palette.accent),
        ("Output tokens", usage.output_tokens, palette.accent_text),
        (
            "Attachments & context",
            usage.attached_tokens,
            palette.text_secondary,
        ),
    ];
    if let Some(cap) = usage.window_tokens.filter(|&w| w > 0) {
        rows.push(("Free", cap.saturating_sub(used), palette.row_selected));
    }

    let summary_tail = match (usage.window_tokens.filter(|&w| w > 0), usage.pct()) {
        (Some(cap), Some(pct)) => format!("/ {} · {pct}%", fmt_tokens(cap)),
        _ => "· Window: not reported".to_owned(),
    };
    let footer_note = if usage.window_tokens.is_some_and(|w| w > 0) {
        "Window reported by harness"
    } else {
        "Window: not reported"
    };

    let mut pop = popover_shell(palette).w(px(300.0)).p(px(12.0)).child(
        h_flex()
            .gap(px(6.0))
            .items_baseline()
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Context window"),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_primary)
                    .child(fmt_tokens(used)),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(summary_tail),
            ),
    );

    if let Some(cap) = usage.window_tokens.filter(|&w| w > 0) {
        let mut bar = h_flex()
            .h(px(8.0))
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(palette.row_selected)
            .my(px(8.0));
        for (_, count, color) in &rows[..3] {
            if *count > 0 {
                let frac = (*count).min(cap) as f32 / cap as f32;
                bar = bar.child(div().h_full().w(relative(frac)).bg(*color));
            }
        }
        pop = pop.child(bar);
    } else {
        pop = pop.child(div().h(px(6.0)));
    }

    for (label, count, color) in rows {
        pop = pop.child(
            h_flex()
                .h(px(22.0))
                .gap(px(8.0))
                .items_center()
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(color))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(fmt_tokens(count)),
                ),
        );
    }

    pop.child(div().h(px(1.0)).my(px(6.0)).bg(palette.hairline))
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(palette.text_muted)
                .child(footer_note),
        )
        .into_any_element()
}

fn fmt_tokens(tokens: u64) -> String {
    if tokens >= 1_000 {
        format!("{:.1}k", (tokens as f64) / 1000.0)
    } else {
        tokens.to_string()
    }
}
