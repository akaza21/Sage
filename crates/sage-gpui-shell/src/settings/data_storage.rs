//! 2-phase async storage headroom UI and cancellable scanner lifecycle (`#1425`)
//! for Sage's Settings -> Data page in Surface.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, Div, InteractiveElement as _, ParentElement, Styled, div, px};
use gpui_component::{IconName, h_flex, v_flex};
use sage_workbench_store::{QuotaDimension, QuotaSeverity, StorageMeasurement};

use super::SettingsView;
use super::data_storage_model::{
    DataStorageState, build_storage_headroom_rows, format_quota_meter, quota_dimension_label,
    severity_label,
};
use super::rows::{count_badge, error_text, muted_text, row_title, section_with_right, split_row};
use super::ui::{action_button, card_row, format_mb, linear_card, status_badge, utilization_bar};
use sage_gpui_core::theme::{SagePalette, ui_px};

fn severity_colors(severity: QuotaSeverity, palette: SagePalette) -> (gpui::Hsla, gpui::Hsla) {
    match severity {
        QuotaSeverity::Healthy => (palette.diff_add_bg, palette.success),
        QuotaSeverity::Warning => (palette.row_selected, palette.warning),
        QuotaSeverity::Critical | QuotaSeverity::Full => (palette.danger_surface, palette.danger),
    }
}

pub(super) fn render_storage_headroom_section(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let ds = &view.data_storage;
    let refresh = action_button(
        "data-storage-refresh",
        if ds.headroom_loading || ds.external_loading {
            "Scanning…"
        } else {
            "Refresh"
        },
        IconName::RefreshCw,
        ds.headroom_loading,
        palette,
        cx.listener(|this, _, _, cx| this.refresh_data_storage(cx)),
    );
    let mut card = linear_card(palette);
    if let Some(err) = &ds.headroom_error {
        card = card.child(card_row().child(error_text(err.clone(), palette)));
    } else if let Some(snap) = &ds.headroom {
        let rows = build_storage_headroom_rows(snap);
        let (badge_bg, badge_fg) = severity_colors(snap.limiting_quota.severity, palette);
        let limiting_title = rows.iter().find(|r| r.is_limiting).map_or_else(
            || quota_dimension_label(snap.limiting_quota.dimension).to_owned(),
            |r| r.label.clone(),
        );
        let limiting_ratio =
            (snap.limiting_quota.utilization_bps as f32 / 10_000.0).clamp(0.0, 1.0);
        let limiting_row = card_row()
            .debug_selector(|| "data-limiting-quota".to_owned())
            .gap(px(6.0))
            .child(split_row(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(row_title(
                        format!("Limiting quota: {limiting_title}"),
                        palette,
                    ))
                    .child(status_badge(
                        severity_label(snap.limiting_quota.severity),
                        badge_bg,
                        badge_fg,
                    )),
                muted_text(px(12.0), format_quota_meter(&snap.limiting_quota), palette),
            ))
            .child(utilization_bar(limiting_ratio, badge_fg, palette))
            .child(muted_text(px(12.0), snap.guidance_message(), palette));

        let roots_detail = format!(
            "{} active · {} archived Surface threads ({} active / {} archived stored chats; {} / {}) · sage.db {} (freelist {} · WAL {}) · sidecars {}",
            snap.active_roots,
            snap.archived_roots,
            snap.active_chats,
            snap.archived_chats,
            snap.total_chats,
            snap.chats_limit,
            format_mb(snap.physical.main_file_bytes),
            format_mb(snap.physical.freelist_bytes()),
            format_mb(snap.physical.wal_file_bytes),
            format_mb(snap.sidecar_dbs.total_bytes()),
        );
        let key_meters = h_flex()
            .flex_wrap()
            .gap_x(px(16.0))
            .gap_y(px(6.0))
            .children(
                rows.into_iter()
                    .filter(|r| {
                        !r.is_limiting
                            && matches!(
                                r.dimension,
                                QuotaDimension::GlobalChats
                                    | QuotaDimension::GlobalSessions
                                    | QuotaDimension::GlobalItems
                                    | QuotaDimension::PhysicalMainDbBytes
                            )
                    })
                    .take(4)
                    .map(|r| {
                        let (_, bar_fg) = severity_colors(r.severity, palette);
                        v_flex()
                            .flex_1()
                            .min_w(px(220.0))
                            .gap(px(2.0))
                            .child(split_row(
                                div()
                                    .text_size(ui_px(11.5))
                                    .text_color(palette.text_secondary)
                                    .child(r.label),
                                muted_text(px(11.0), r.detail, palette),
                            ))
                            .child(utilization_bar(r.ratio, bar_fg, palette))
                    }),
            );
        let meters_row = card_row()
            .gap(px(6.0))
            .border_t_1()
            .border_color(palette.hairline)
            .child(key_meters)
            .child(muted_text(px(11.5), roots_detail, palette));
        card = card
            .child(limiting_row)
            .child(meters_row)
            .child(render_external_breakdown_row(ds, palette));
    } else {
        card = card.child(card_row().child(muted_text(
            px(12.0),
            "Loading SQLite storage headroom…",
            palette,
        )));
    }
    section_with_right(
        "Storage Headroom",
        "Exact logical quota headroom and physical disk footprint for this local profile.",
        refresh,
        card,
        palette,
    )
}

fn render_external_breakdown_row(ds: &DataStorageState, palette: SagePalette) -> Div {
    let mut row = card_row()
        .debug_selector(|| "data-external-storage".to_owned())
        .gap(px(4.0))
        .border_t_1()
        .border_color(palette.hairline);
    if ds.external_loading {
        return row
            .child(split_row(
                row_title("External Profile Storage", palette),
                count_badge("Scanning…", palette),
            ))
            .child(muted_text(
                px(12.0),
                "Measuring artifacts, media blobs, backups, browser profile, and voice models off the UI thread…",
                palette,
            ));
    }
    let Some(ext) = &ds.external else {
        return row
            .child(row_title("External Profile Storage", palette))
            .child(muted_text(px(12.0), "Not scanned yet.", palette));
    };
    let fmt = |m: &StorageMeasurement| match m {
        StorageMeasurement::Measured { bytes, files } => {
            format!("{} ({files} files)", format_mb(*bytes))
        }
        StorageMeasurement::Pending => "Pending…".to_owned(),
        StorageMeasurement::Cancelled => "Cancelled".to_owned(),
        StorageMeasurement::Unavailable(_) => "Unavailable".to_owned(),
    };
    let detail = format!(
        "Mirrors {} · Media blobs {} · Images {} · Backups {} · Browser {} · Voice {}",
        fmt(&ext.artifact_mirrors),
        fmt(&ext.artifact_media_blobs),
        fmt(&ext.prompt_image_artifacts),
        fmt(&ext.migration_backups),
        fmt(&ext.browser_data),
        fmt(&ext.voice_downloads),
    );
    row = row
        .child(split_row(
            row_title("External Profile Storage", palette),
            count_badge(format_mb(ext.total_measured_bytes), palette),
        ))
        .child(muted_text(px(12.0), detail, palette));
    if ext.truncated_by_entry_cap {
        row = row.child(muted_text(
            px(11.5),
            "Scan reached the 200,000-entry safety cap; totals represent a lower bound.",
            palette,
        ));
    }
    row
}

impl SettingsView {
    pub(super) fn cancel_data_storage_scan(&mut self) {
        self.data_storage.scan_generation = self.data_storage.scan_generation.wrapping_add(1);
        if let Some(flag) = self.data_storage.external_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.data_storage.headroom_task = None;
        self.data_storage.external_task = None;
        self.data_storage.headroom_loading = false;
        self.data_storage.external_loading = false;
    }

    pub(super) fn ensure_data_storage_loaded(&mut self, cx: &mut Context<Self>) {
        let current_gen = self.state.read(cx).runtime.storage_write_generation();
        let is_fresh = self
            .data_storage
            .headroom
            .as_ref()
            .is_some_and(|h| h.write_generation == current_gen);
        if !is_fresh && !self.data_storage.headroom_loading {
            self.refresh_data_storage(cx);
        }
    }

    pub(super) fn refresh_data_storage(&mut self, cx: &mut Context<Self>) {
        self.cancel_data_storage_scan();
        let generation = self.data_storage.scan_generation;
        self.data_storage.headroom_loading = true;
        self.data_storage.headroom_error = None;
        self.data_storage.headroom_task = self.in_background(
            cx,
            |runtime| runtime.load_storage_headroom(),
            move |this, res, _| {
                if this.data_storage.scan_generation != generation {
                    return;
                }
                this.data_storage.headroom_loading = false;
                match res {
                    Ok(snap) => {
                        this.data_storage.headroom = Some(snap);
                        this.data_storage.headroom_error = None;
                    }
                    Err(err) => {
                        this.data_storage.headroom_error = Some(err.public_message());
                    }
                }
            },
        );

        let cancel = Arc::new(AtomicBool::new(false));
        self.data_storage.external_cancel = Some(Arc::clone(&cancel));
        self.data_storage.external_loading = true;
        let voice_folder = self
            .state
            .read(cx)
            .runtime
            .settings()
            .voice_preferences()
            .ok()
            .and_then(|p| p.model_folder)
            .map(PathBuf::from);
        self.data_storage.external_task = self.in_background(
            cx,
            move |runtime| runtime.scan_external_storage(voice_folder.as_deref(), &cancel),
            move |this, res, _| {
                if this.data_storage.scan_generation != generation {
                    return;
                }
                this.data_storage.external_loading = false;
                this.data_storage.external_cancel = None;
                if let Ok(ext) = res
                    && !ext.cancelled
                {
                    this.data_storage.external = Some(ext);
                }
            },
        );
    }
}
