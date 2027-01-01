//! `Artifacts` and `Referenced Threads` sections for `Overview`.

use gpui::{
    Entity, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::IconName;
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_parts::{count_pill, counted_section, link_row, row_label};
use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::state::{PendingArtifactFocus, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{picks, tinted_icon};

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
    let open = |focus: PendingArtifactFocus| {
        picks(state, move |s, _, cx| {
            s.open_artifact_in_right_pane(Some(focus.clone()), cx)
        })
    };
    let rows = artifacts.iter().enumerate().map(|(idx, row)| {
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
        link_row(format!("ov-art-{idx}"), row.title.clone(), 25.0, palette)
            .on_click(open(PendingArtifactFocus::Id(row.artifact_id.clone())))
            .child(icon)
            .child(row_label(row.title.clone(), palette))
            .children((row.unresolved > 0).then(|| pill(row.unresolved.to_string(), true)))
            .children(row.badge.as_ref().map(|(t, a)| pill(t.clone(), *a)))
    });
    let all = (total_count > artifacts.len()).then(|| {
        let label = format!("Browse all {total_count}");
        link_row("ov-art-all", label.clone(), 25.0, palette)
            .on_click(open(PendingArtifactFocus::All))
            .child(tinted_icon(
                AssetIcon::LayoutDashboard,
                12.5,
                palette.text_muted,
            ))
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
