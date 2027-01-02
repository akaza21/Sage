//! Background multi-harness session import panel shared by `Settings -> Harnesses`
//! and Onboarding Steps 3–4.

mod progress;

use gpui::{
    App, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::event::WireSessionImportState;
use sage_host_protocol::rpc::WireImportHarnessScan;

pub(super) use self::progress::render_import_progress_card;
use self::progress::render_import_progress_row;
use super::rows::{
    buttons, error_text, muted_text, note_row, row_title, rows_card, section_with_right, split_row,
    switch_row,
};
use super::ui::{action_button, card_row, status_badge, subtle_action_button};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::state::{SessionImportUiState, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::{check_mark, picks};

pub(super) fn render_import_sessions_section(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &App,
) -> Div {
    let s = state.read(cx);
    let rescan = if s.session_import.scanning {
        busy_button("settings-import-rescan", "Scanning…", palette)
    } else {
        action_button(
            "settings-import-rescan",
            "Rescan",
            IconName::RefreshCw,
            s.session_import.is_running(),
            palette,
            picks(state, |s, _, cx| s.scan_importable_sessions(cx)),
        )
    };
    let hide = action_button(
        "settings-import-hide",
        "Hide",
        IconName::Close,
        false,
        palette,
        picks(state, |s, _, cx| s.toggle_import_panel(cx)),
    );
    let mut rows = render_import_rows(state, "settings-import", palette, cx);
    rows.push(render_import_footer_row(
        state,
        "settings-import",
        palette,
        cx,
    ));
    section_with_right(
        "Import Session History",
        "Bring past Claude Code, Codex, Antigravity, and Pi conversations into Sage. Imported chats start in Done and open immediately when you follow up.",
        buttons([rescan, hide]),
        rows_card(rows, palette),
        palette,
    )
}

pub(super) fn render_import_rows(
    state: &Entity<WorkbenchState>,
    id_prefix: &'static str,
    palette: SagePalette,
    cx: &App,
) -> Vec<Div> {
    let s = state.read(cx);
    let import = &s.session_import;
    let mut rows = Vec::new();
    if let Some(progress_row) = render_import_progress_row(state, id_prefix, false, palette, cx) {
        rows.push(progress_row);
    }
    if let Some(err) = &import.scan_error {
        rows.push(card_row().child(error_text(format!("Scan failed: {err}"), palette)));
        return rows;
    }
    if import.scanning && import.scan.is_none() {
        rows.push(note_row(
            "Scanning installed harnesses for session history…",
            palette,
        ));
        return rows;
    }
    let Some(scan) = &import.scan else {
        rows.push(note_row(
            "Click Rescan to check for existing harness sessions.",
            palette,
        ));
        return rows;
    };
    if scan.headroom_reached {
        rows.push(card_row().child(
            muted_text(
                px(12.0),
                "Storage is near Sage's 80% import headroom limit. Clean up old chats in Settings → Data before importing more history.",
                palette,
            )
            .text_color(palette.warning),
        ));
    }
    if scan.harnesses.is_empty() {
        rows.push(note_row(
            "No importable sessions were found for installed harnesses on this host.",
            palette,
        ));
    } else {
        for item in &scan.harnesses {
            rows.push(render_harness_scan_row(
                state,
                id_prefix,
                item,
                &s.harnesses,
                import,
                palette,
            ));
        }
    }
    let (create_id, deleted_id) = if id_prefix == "onboard-import" {
        (
            "onboard-import-create-projects",
            "onboard-import-include-deleted",
        )
    } else {
        (
            "settings-import-create-projects",
            "settings-import-include-deleted",
        )
    };
    let create_missing = import.create_missing_projects;
    rows.push(switch_row(
        create_id,
        "Create projects for unmatched folders",
        "Off by default: unmatched sessions stay in unscoped history without adding empty folders.",
        create_missing,
        palette,
        picks(state, move |s, _, cx| {
            s.set_import_create_missing_projects(!create_missing, cx);
        }),
    ));
    if import.has_purged_sessions() {
        let include_deleted = import.include_deleted;
        rows.push(switch_row(
            deleted_id,
            "Include previously deleted imports",
            "Re-import sessions whose imported chats were deleted earlier.",
            include_deleted,
            palette,
            picks(state, move |s, _, cx| {
                s.set_import_include_deleted(!include_deleted, cx);
            }),
        ));
    }
    rows
}

fn render_import_footer_row(
    state: &Entity<WorkbenchState>,
    id_prefix: &'static str,
    palette: SagePalette,
    cx: &App,
) -> Div {
    let import = &state.read(cx).session_import;
    let count = import.selected_importable_count();
    let completed = import.progress.as_ref().is_some_and(|p| {
        matches!(
            p.state,
            WireSessionImportState::Completed | WireSessionImportState::StoppedAtHeadroom
        ) && p.imported > 0
    });
    let label = if count > 0 {
        format!("Import {count} in background")
    } else {
        "Import in background".to_owned()
    };
    let start_btn = if import.is_running() {
        busy_button(format!("{id_prefix}-start"), "Importing…", palette)
    } else {
        action_button(
            format!("{id_prefix}-start"),
            label,
            IconName::ArrowDown,
            count == 0,
            palette,
            picks(state, |s, _, cx| {
                s.start_session_import(cx);
            }),
        )
    };
    let open_done = completed.then(|| {
        subtle_action_button(
            format!("{id_prefix}-footer-open-done"),
            "Open Done threads",
            palette,
            picks(state, |s, _, cx| s.open_imported_done_threads(cx)),
        )
        .into_any_element()
    });
    card_row().child(split_row(
        div().flex_1().min_w(px(180.0)).child(muted_text(
            px(11.5),
            "Runs in the background — you can keep working while sessions land in Done.",
            palette,
        )),
        buttons(std::iter::once(start_btn.into_any_element()).chain(open_done)),
    ))
}

fn render_harness_scan_row(
    state: &Entity<WorkbenchState>,
    id_prefix: &'static str,
    item: &WireImportHarnessScan,
    harnesses: &[HarnessDefinition],
    import: &SessionImportUiState,
    palette: SagePalette,
) -> Div {
    let available = import.available_count(item);
    let selected = import.is_harness_selected(&item.harness_id);
    let summary = format_harness_scan_counts(item, available);
    let icon = harnesses
        .iter()
        .find(|h| h.id == item.harness_id)
        .map(|h| harness_icon(h, 16.0, &palette))
        .unwrap_or_else(|| {
            Icon::new(IconName::Bot)
                .small()
                .text_color(palette.text_muted)
                .into_any_element()
        });
    let hid = item.harness_id.clone();
    let row_id = SharedString::from(format!("{id_prefix}-harness-{}", item.harness_id));
    let selector = row_id.clone();
    let (badge_bg, badge_fg) = if available > 0 {
        (palette.accent_surface, palette.accent_text)
    } else {
        (palette.row_selected, palette.text_muted)
    };
    card_row().child(
        h_flex()
            .id(row_id)
            .debug_selector(move || selector.to_string())
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .when(!import.is_running() && available > 0, |el| {
                el.cursor_pointer().on_click(picks(state, move |s, _, cx| {
                    s.toggle_import_harness(&hid, cx);
                }))
            })
            .when(available == 0, |el| el.opacity(0.62))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.0))
                    .child(check_mark(selected && available > 0, palette))
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.5))
                            .child(row_title(item.display_name.clone(), palette))
                            .child(muted_text(px(11.5), summary, palette).truncate())
                            .when_some(item.error.clone(), |col, err| {
                                col.child(error_text(err, palette))
                            }),
                    ),
            )
            .child(status_badge(format!("{available} new"), badge_bg, badge_fg)),
    )
}

fn format_harness_scan_counts(item: &WireImportHarnessScan, available: u32) -> String {
    if item.total_found == 0 {
        return "No local sessions found.".to_owned();
    }
    let mut parts = vec![format!("{available} ready to import")];
    if item.already_imported > 0 {
        parts.push(format!("{} already in Sage", item.already_imported));
    }
    if item.purged_count > 0 {
        parts.push(format!("{} previously deleted", item.purged_count));
    }
    parts.join(" · ")
}
