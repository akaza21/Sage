//! Live progress and terminal outcome banner for background multi-harness session import.

use gpui::{
    App, Div, Entity, Hsla, IntoElement as _, ParentElement as _, Styled as _,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex};
use sage_host_protocol::event::{WireSessionImportProgress, WireSessionImportState};

use crate::settings::rows::{buttons, error_text, muted_text, split_row};
use crate::settings::ui::{
    action_button, card_row, linear_card, status_badge, subtle_action_button, utilization_bar,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::picks;

pub(in crate::settings) fn render_import_progress_card(
    state: &Entity<WorkbenchState>,
    id_prefix: &'static str,
    show_open_done: bool,
    palette: SagePalette,
    cx: &App,
) -> Option<Div> {
    let row = render_import_progress_row(state, id_prefix, show_open_done, palette, cx)?;
    Some(linear_card(palette).child(row))
}

pub(super) fn render_import_progress_row(
    state: &Entity<WorkbenchState>,
    id_prefix: &'static str,
    show_open_done: bool,
    palette: SagePalette,
    cx: &App,
) -> Option<Div> {
    let p = state.read(cx).session_import.progress.as_ref()?;
    if p.state == WireSessionImportState::Idle {
        return None;
    }
    let processed = p
        .imported
        .saturating_add(p.skipped_existing)
        .saturating_add(p.skipped_headroom)
        .saturating_add(p.skipped_unsupported)
        .saturating_add(p.failed);
    let total = p.total_discovered.max(processed).max(1);
    let ratio = (processed as f32 / total as f32).clamp(0.0, 1.0);
    let (badge, bg, fg, detail) = format_progress_summary(p, processed, total, palette);

    let right_btn = match p.state {
        WireSessionImportState::Running => Some(
            action_button(
                format!("{id_prefix}-cancel"),
                "Cancel",
                IconName::Close,
                false,
                palette,
                picks(state, |s, _, cx| s.cancel_session_import(cx)),
            )
            .into_any_element(),
        ),
        WireSessionImportState::Completed | WireSessionImportState::StoppedAtHeadroom
            if show_open_done && p.imported > 0 =>
        {
            Some(
                subtle_action_button(
                    format!("{id_prefix}-open-done"),
                    "Open Done threads",
                    palette,
                    picks(state, |s, _, cx| s.open_imported_done_threads(cx)),
                )
                .into_any_element(),
            )
        }
        _ => None,
    };

    let current = (p.state == WireSessionImportState::Running)
        .then(|| match (&p.current_harness, &p.current_title) {
            (Some(h), Some(t)) => Some(format!("{h}: {t}")),
            (Some(h), None) => Some(format!("Scanning {h}…")),
            (None, Some(t)) => Some(t.clone()),
            (None, None) => None,
        })
        .flatten();

    Some(
        card_row()
            .gap(px(8.0))
            .child(split_row(
                h_flex()
                    .gap(px(8.0))
                    .flex_1()
                    .min_w_0()
                    .child(status_badge(badge, bg, fg))
                    .child(muted_text(px(12.0), detail, palette).truncate()),
                buttons(right_btn),
            ))
            .when_some(current, |row, text| {
                row.child(muted_text(px(11.5), text, palette).truncate())
            })
            .when(p.state == WireSessionImportState::Running, |row| {
                row.child(utilization_bar(ratio, palette.accent, palette))
            })
            .when_some(p.error.clone(), |row, err| {
                row.child(error_text(err, palette))
            }),
    )
}

fn format_progress_summary(
    p: &WireSessionImportProgress,
    processed: u32,
    total: u32,
    palette: SagePalette,
) -> (&'static str, Hsla, Hsla, String) {
    match p.state {
        WireSessionImportState::Running => (
            "Importing",
            palette.accent_surface,
            palette.accent_text,
            format!("Imported {} ({processed} / {total})", p.imported),
        ),
        WireSessionImportState::Completed => {
            let mut parts = vec![format!("{} imported", p.imported)];
            if p.skipped_existing > 0 {
                parts.push(format!("{} skipped", p.skipped_existing));
            }
            if p.failed > 0 {
                parts.push(format!("{} failed", p.failed));
            }
            (
                "Imported",
                palette.diff_add_bg,
                palette.success,
                parts.join(" · "),
            )
        }
        WireSessionImportState::StoppedAtHeadroom => (
            "80% headroom reached",
            palette.row_selected,
            palette.warning,
            format!(
                "Imported {} ({} skipped at headroom)",
                p.imported, p.skipped_headroom
            ),
        ),
        WireSessionImportState::Cancelled => (
            "Cancelled",
            palette.row_selected,
            palette.text_muted,
            format!("Imported {} before cancellation", p.imported),
        ),
        WireSessionImportState::Failed => (
            "Failed",
            palette.danger_surface,
            palette.danger,
            format!("Imported {} before error", p.imported),
        ),
        WireSessionImportState::Idle => (
            "Idle",
            palette.row_selected,
            palette.text_muted,
            String::new(),
        ),
    }
}
