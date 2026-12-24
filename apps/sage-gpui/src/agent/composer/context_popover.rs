//! Context window (`% left`) usage model and `300px` breakdown popover.

use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::h_flex;
use sage_domain::harness::ModelOption;

use crate::popover::popover_surface;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(crate) struct ContextUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub attached_tokens: u64,
    pub window_tokens: Option<u64>,
}

impl ContextUsage {
    pub(crate) fn used(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.attached_tokens)
    }

    pub(crate) fn pct(&self) -> Option<u32> {
        let cap = self.window_tokens.filter(|&w| w > 0)?;
        Some(((self.used().min(cap) * 100) / cap) as u32)
    }
}

pub(crate) fn chat_context_usage(state: &WorkbenchState, chat_key: &str) -> ContextUsage {
    let selection = state.selection_for_chat(chat_key);
    let harness = selection.harness_id.as_deref();
    let fallback_window = harness
        .filter(|id| state.harnesses.iter().any(|harness| harness.id == *id))
        .or_else(|| Some(state.selected_harness()?.id.as_str()))
        .and_then(|id| {
            let models = state.cached_models_for_harness(id);
            ModelOption::launched(models, selection.model_id.as_deref())?.context_window
        });
    let (attachments, chips) = (
        state.attachments_for(chat_key),
        state.context_chips_for(chat_key),
    );
    // `turns` is newest-first; take the most recent turn with usage data.
    let usage = state.chat_pages.get(chat_key).and_then(|c| {
        c.page
            .turns
            .as_slice()
            .iter()
            .find_map(|t| t.usage.as_ref())
    });
    let bytes: usize = attachments.iter().map(|a| a.content.len()).sum::<usize>()
        + chips.iter().map(|c| c.payload.len()).sum::<usize>();
    ContextUsage {
        input_tokens: usage.map(|u| u.input_tokens).unwrap_or(0),
        output_tokens: usage.map(|u| u.output_tokens).unwrap_or(0),
        attached_tokens: (bytes / 4) as u64,
        window_tokens: usage
            .and_then(|u| u.context_window)
            .or(fallback_window)
            .map(u64::from),
    }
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

    let left_label = usage
        .pct()
        .map(|pct| format!("{}% left", 100u32.saturating_sub(pct)))
        .unwrap_or_else(|| "Not reported".to_owned());
    let used_caption = match usage.window_tokens.filter(|&w| w > 0) {
        Some(cap) => format!("{} / {} tokens used", fmt_tokens(used), fmt_tokens(cap)),
        None => format!("{} tokens used", fmt_tokens(used)),
    };

    let mut pop = popover_surface(palette)
        .w(px(300.0))
        .p(px(12.0))
        .child(
            h_flex()
                .justify_between()
                .items_baseline()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Context window"),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent_text)
                        .child(left_label),
                ),
        )
        .child(
            div()
                .pt(px(2.0))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(used_caption),
        );

    if let Some(cap) = usage.window_tokens.filter(|&w| w > 0) {
        let denom = cap.max(used).max(1) as f32;
        let mut bar = h_flex()
            .h(px(7.0))
            .rounded_full()
            .overflow_hidden()
            .bg(palette.row_selected)
            .my(px(8.0));
        for (_, count, color) in &rows[..3] {
            if *count > 0 {
                let frac = (*count as f32 / denom).clamp(0.0, 1.0);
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

    pop.into_any_element()
}

fn fmt_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", (tokens as f64) / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", (tokens as f64) / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub(crate) fn render_context_ring(pct: u8, palette: SagePalette) -> impl IntoElement {
    // GG3: keep the closed muted track clearly legible and hide sub-5% sliver arcs so a low-usage
    // context indicator never reads as a stuck loading spinner; hover popover still shows exact %.
    let track = if palette.is_dark {
        palette.text_muted.opacity(0.45)
    } else {
        palette.text_muted.opacity(0.38)
    };
    let fill = if pct >= 85 {
        palette.danger
    } else if pct >= 65 {
        palette.warning
    } else if palette.is_dark {
        palette.text_body
    } else {
        palette.text_secondary
    };
    // S-024: pair the static ring meter with a subtle percentage readout so it never reads as a
    // perpetual loading spinner.
    h_flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .relative()
                .size(px(14.0))
                .child(
                    gpui::svg()
                        .path(crate::theme::context_ring_track_svg_path())
                        .size(px(14.0))
                        .text_color(track),
                )
                .when(pct >= 5, |d| {
                    d.child(
                        div().absolute().inset_0().child(
                            gpui::svg()
                                .path(crate::theme::context_ring_fill_svg_path(pct))
                                .size(px(14.0))
                                .text_color(fill),
                        ),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(if pct >= 65 { fill } else { palette.text_muted })
                .child(format!("{pct}%")),
        )
}
