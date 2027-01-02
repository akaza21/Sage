//! Context window (`% left`) usage model and `300px` breakdown popover.

use gpui::{
    AnyElement, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::{StyledExt as _, h_flex};
use sage_domain::harness::ModelOption;

use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, context_ring_fill_svg_path, context_ring_track_svg_path};
use sage_gpui_core::ui::words;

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
    let attachments = state.attachments_for(chat_key);
    let chips = state.context_chips_for(chat_key);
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
    let window = usage.window_tokens.filter(|&tokens| tokens > 0);
    if let Some(cap) = window {
        rows.push(("Free", cap.saturating_sub(used), palette.row_selected));
    }
    let left = usage.pct().map_or_else(
        || "Not reported".to_owned(),
        |pct| format!("{}% left", 100u32.saturating_sub(pct)),
    );
    let caption = match window {
        Some(cap) => format!("{} / {} tokens used", fmt_tokens(used), fmt_tokens(cap)),
        None => format!("{} tokens used", fmt_tokens(used)),
    };
    let bar = match window {
        Some(cap) => {
            let whole = cap.max(used) as f32;
            let parts = rows[..3].iter().filter(|(_, count, _)| *count > 0);
            h_flex()
                .h(px(7.0))
                .rounded_full()
                .overflow_hidden()
                .bg(palette.row_selected)
                .my(px(8.0))
                .children(parts.map(|(_, count, color)| {
                    div().h_full().w(relative(*count as f32 / whole)).bg(*color)
                }))
        }
        None => div().h(px(6.0)),
    };
    let heading = |color, text: String| words(13.0, color, text).font_semibold();
    popover_surface(palette)
        .w(px(300.0))
        .p(px(12.0))
        .child(
            h_flex()
                .justify_between()
                .items_baseline()
                .child(heading(palette.text_primary, "Context window".to_owned()))
                .child(heading(palette.accent_text, left)),
        )
        .child(words(11.5, palette.text_muted, caption).pt(px(2.0)))
        .child(bar)
        .children(rows.into_iter().map(|(label, count, color)| {
            h_flex()
                .h(px(22.0))
                .gap(px(8.0))
                .items_center()
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(color))
                .child(words(12.0, palette.text_body, label).flex_1())
                .child(words(12.0, palette.text_muted, fmt_tokens(count)))
        }))
        .into_any_element()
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
    let ring = |path: SharedString, color| gpui::svg().path(path).size(px(14.0)).text_color(color);
    // S-024: pair the static ring meter with a subtle percentage readout so it never reads as a
    // perpetual loading spinner.
    h_flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .relative()
                .size(px(14.0))
                .child(ring(context_ring_track_svg_path().into(), track))
                .when(pct >= 5, |meter| {
                    let used = ring(context_ring_fill_svg_path(pct), fill);
                    meter.child(div().absolute().inset_0().child(used))
                }),
        )
        .child(words(
            11.0,
            if pct >= 65 { fill } else { palette.text_muted },
            format!("{pct}%"),
        ))
}
