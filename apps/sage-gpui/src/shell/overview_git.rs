//! `Artifacts` and `Referenced Threads` sections for the floating `Overview` popover.

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_tasks::count_pill;
use crate::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

/// One Overview `Artifacts` row: a real artifact (`artifact_id`) switches the right pane to
/// that exact artifact; the trailing changed-files row (`None`) opens `Changes`.
pub(super) struct OverviewArtifactRow {
    pub label: String,
    pub artifact_id: Option<String>,
}

pub(super) fn render_artifacts_section(
    state: &Entity<WorkbenchState>,
    artifacts: &[OverviewArtifactRow],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Artifacts"),
                )
                .child(count_pill(artifacts.len().to_string(), palette)),
        );

    for (idx, row) in artifacts.iter().enumerate() {
        let st = state.clone();
        let target = row.artifact_id.clone();
        let icon = if target.is_none() {
            Icon::new(AssetIcon::FileDiff)
        } else {
            Icon::new(IconName::File)
        };
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-art-{idx}")))
                .debug_selector(move || format!("ov-art-{idx}"))
                .h(px(25.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| match target.clone() {
                        Some(id) => {
                            s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(id)), cx);
                        }
                        None => s.open_right_pane_lens(RightPaneLens::Changes, cx),
                    });
                })
                .child(icon.size(px(12.5)).text_color(palette.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(row.label.clone()),
                ),
        );
    }
    sec
}

pub(super) fn render_referenced_threads_section(
    state: &Entity<WorkbenchState>,
    threads: &[(String, String, String)],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Referenced Threads"),
                )
                .child(count_pill(threads.len().to_string(), palette)),
        );

    for (idx, (pid, cid, title)) in threads.iter().enumerate() {
        let st = state.clone();
        let pid_c = pid.clone();
        let cid_c = cid.clone();
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-ref-{idx}")))
                .h(px(25.0))
                .px(px(8.0))
                .gap(px(7.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.jump_to_referenced_thread(&pid_c, cid_c.clone(), cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::MessageSquare)
                        .size(px(12.5))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(title.clone()),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(11.0))
                        .text_color(palette.text_dim),
                ),
        );
    }
    sec
}
