//! `Artifacts` and `Referenced Threads` sections for `Overview`.

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_parts::{counted_section, link_row, row_label};
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::picks;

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
) -> impl IntoElement {
    let rows = artifacts.iter().enumerate().map(|(idx, row)| {
        let artifact_id = row.artifact_id.clone();
        link_row(format!("ov-art-{idx}"), row.label.clone(), 25.0, palette)
            .debug_selector(move || format!("ov-art-{idx}"))
            .on_click(picks(state, move |state, _, cx| {
                let artifact = PendingArtifactFocus::Id(artifact_id.clone());
                state.open_artifact_in_right_pane(Some(artifact), cx);
            }))
            .child(
                Icon::new(IconName::File)
                    .size(px(12.5))
                    .text_color(palette.text_muted),
            )
            .child(row_label(row.label.clone(), palette))
    });
    counted_section("Artifacts", total_count, palette).children(rows)
}

pub(super) fn render_referenced_threads_section(
    state: &Entity<WorkbenchState>,
    threads: &[(String, String, String)],
    palette: SagePalette,
) -> impl IntoElement {
    let rows = threads.iter().enumerate().map(|(idx, thread)| {
        let (project_id, chat_id, title) = thread.clone();
        link_row(format!("ov-ref-{idx}"), title.clone(), 25.0, palette)
            .gap(px(7.0))
            .on_click(picks(state, move |state, _, cx| {
                state.jump_to_referenced_thread(&project_id, chat_id.clone(), cx);
            }))
            .child(
                Icon::new(AssetIcon::MessageSquare)
                    .size(px(12.5))
                    .text_color(palette.text_muted),
            )
            .child(row_label(title, palette))
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_dim),
            )
    });
    counted_section("Referenced Threads", threads.len(), palette).children(rows)
}
