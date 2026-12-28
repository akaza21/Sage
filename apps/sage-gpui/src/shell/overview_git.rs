//! `Artifacts` and `Referenced Threads` sections for `Overview`.

use gpui::{
    Entity, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::IconName;
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_parts::{count_pill, counted_section, link_row, row_label};
use crate::agent::artifact_surface::{ArtifactOrigin, ChatArtifact, artifact_kind_icon};
use crate::file_icons::render_file_icon;
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{picks, tinted_icon};

/// One Overview `Artifacts` row pointing to a real artifact in the right pane.
#[derive(PartialEq)]
pub(super) struct OverviewArtifactRow {
    pub artifact_id: String,
    pub title: String,
    pub icon: AssetIcon,
    pub workspace_path: Option<String>,
    pub badge: Option<(String, bool)>,
    pub unresolved: usize,
}

impl OverviewArtifactRow {
    pub(super) fn from_artifact(art: &ChatArtifact, unresolved: usize) -> Self {
        let workspace_path = if let ArtifactOrigin::WorkspaceFile { resource, .. } = &art.origin {
            Some(resource.relative_path.clone())
        } else {
            None
        };
        Self {
            artifact_id: art.id.clone(),
            title: art.title.clone(),
            icon: artifact_kind_icon(art.kind, &art.lang),
            workspace_path,
            badge: art.badge_label(),
            unresolved,
        }
    }
}

pub(super) fn render_artifacts_section(
    state: &Entity<WorkbenchState>,
    artifacts: &[OverviewArtifactRow],
    total_count: usize,
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let pill = |text: String, accent: bool| {
        let p = count_pill(text, palette).flex_shrink_0();
        if accent {
            p.bg(palette.accent_surface).text_color(palette.accent_text)
        } else {
            p
        }
    };
    let rows = artifacts.iter().enumerate().map(|(idx, row)| {
        let artifact_id = row.artifact_id.clone();
        let live = row.badge.as_ref().is_some_and(|(_, l)| *l);
        let tint = if live {
            palette.accent_text
        } else {
            palette.text_muted
        };
        let icon = row.workspace_path.as_deref().map_or_else(
            || tinted_icon(row.icon, 12.5, tint).into_any_element(),
            |path| render_file_icon(path, 12.5, &palette),
        );
        let notes = (row.unresolved > 0).then(|| pill(row.unresolved.to_string(), true));
        let ver = row.badge.as_ref().map(|(t, a)| pill(t.clone(), *a));
        let click = picks(state, move |s, _, cx| {
            s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(artifact_id.clone())), cx);
        });
        link_row(format!("ov-art-{idx}"), row.title.clone(), 25.0, palette)
            .on_click(click)
            .child(icon)
            .child(row_label(row.title.clone(), palette))
            .children(notes)
            .children(ver)
    });
    let all = (total_count > artifacts.len()).then(|| {
        let label = format!("Browse all {total_count}");
        let icon = tinted_icon(AssetIcon::LayoutDashboard, 12.5, palette.text_muted);
        link_row("ov-art-all", label.clone(), 25.0, palette)
            .on_click(picks(state, |s, _, cx| {
                s.open_artifact_in_right_pane(Some(PendingArtifactFocus::All), cx)
            }))
            .child(icon)
            .child(row_label(label, palette))
    });
    counted_section("Artifacts", total_count, rows.chain(all), palette)
}

pub(super) fn render_referenced_threads_section(
    state: &Entity<WorkbenchState>,
    threads: &[(String, String, String)],
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let rows = threads.iter().enumerate().map(|(idx, (pid, cid, title))| {
        let (project_id, chat_id) = (pid.clone(), cid.clone());
        let icon = tinted_icon(AssetIcon::MessageSquare, 12.5, palette.text_muted);
        link_row(format!("ov-ref-{idx}"), title.clone(), 25.0, palette)
            .gap(px(7.0))
            .on_click(picks(state, move |s, _, cx| {
                s.jump_to_referenced_thread(&project_id, chat_id.clone(), cx)
            }))
            .child(icon)
            .child(row_label(title.clone(), palette))
            .child(tinted_icon(IconName::ChevronRight, 11.0, palette.text_dim))
    });
    counted_section("Referenced Threads", threads.len(), rows, palette)
}
