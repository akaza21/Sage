//! `Artifacts` and `Referenced Threads` sections for `Overview`.

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::IconName;
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_parts::{counted_section, link_row, row_label};
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{picks, tinted_icon};

/// One Overview `Artifacts` row pointing to a real artifact in the right pane.
#[derive(PartialEq)]
pub(super) struct OverviewArtifactRow {
    pub label: String,
    pub artifact_id: String,
}

pub(super) fn render_artifacts_section(
    state: &Entity<WorkbenchState>,
    artifacts: &[OverviewArtifactRow],
    total_count: usize,
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let rows = artifacts.iter().enumerate().map(|(idx, row)| {
        let artifact_id = row.artifact_id.clone();
        link_row(format!("ov-art-{idx}"), row.label.clone(), 25.0, palette)
            .debug_selector(move || format!("ov-art-{idx}"))
            .on_click(picks(state, move |state, _, cx| {
                let artifact = PendingArtifactFocus::Id(artifact_id.clone());
                state.open_artifact_in_right_pane(Some(artifact), cx);
            }))
            .child(tinted_icon(IconName::File, 12.5, palette.text_muted))
            .child(row_label(row.label.clone(), palette))
    });
    let all = (total_count > artifacts.len()).then(|| {
        let label = format!("Browse all {total_count}");
        link_row("ov-art-all", label.clone(), 25.0, palette)
            .debug_selector(|| "ov-art-all".to_owned())
            .on_click(picks(state, |state, _, cx| {
                state.open_artifact_in_right_pane(Some(PendingArtifactFocus::All), cx);
            }))
            .child(tinted_icon(AssetIcon::LayoutGrid, 12.5, palette.text_muted))
            .child(row_label(label, palette))
    });
    counted_section("Artifacts", total_count, rows.chain(all), palette)
}

pub(super) fn render_referenced_threads_section(
    state: &Entity<WorkbenchState>,
    threads: &[(String, String, String)],
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let rows = threads.iter().enumerate().map(|(idx, thread)| {
        let (project_id, chat_id, title) = thread.clone();
        link_row(format!("ov-ref-{idx}"), title.clone(), 25.0, palette)
            .gap(px(7.0))
            .on_click(picks(state, move |state, _, cx| {
                state.jump_to_referenced_thread(&project_id, chat_id.clone(), cx);
            }))
            .child(tinted_icon(
                AssetIcon::MessageSquare,
                12.5,
                palette.text_muted,
            ))
            .child(row_label(title, palette))
            .child(tinted_icon(IconName::ChevronRight, 11.0, palette.text_dim))
    });
    counted_section("Referenced Threads", threads.len(), rows, palette)
}
