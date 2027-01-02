//! Data settings page: 2-phase storage headroom (`#1425`), profile paths,
//! deduplicated reclaimable-storage preview, verified archive export, crash-recoverable
//! cleanup (`#1431`), keyset-paged archived chats (`#1426`), and layout reset.

use std::path::Path;

use gpui::{Context, Div, InteractiveElement as _, ParentElement, Styled, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;
use sage_workbench_store::{CleanupOptions, CleanupScope, stale_scope};

use super::SettingsView;
use super::data_ops::render_archived_chats_card;
use super::data_storage::render_storage_headroom_section;
use super::data_storage_model::{AggregatedCleanupPreview, VerifiedExportSummary};
use super::rows::{
    buttons, choice_pills, copy_button, muted_text, page, rows_section, section_with_right,
    split_row,
};
use super::ui::{
    action_button, card_row, format_mb, linear_card, meta_kv, segmented_bar, setting_row,
};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::native_dialog::ask_for_path;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

const STALE_CUTOFF_OPTIONS: [(&str, &str, i64); 3] = [
    ("stale-cutoff-30", "30 days", 30),
    ("stale-cutoff-90", "90 days", 90),
    ("stale-cutoff-180", "180 days", 180),
];
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub(super) fn render_data(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let profile_dir = view.profile_dir.clone();
    let copy_dir = profile_dir.clone();
    let profile_path = Path::new(&profile_dir);
    let db_path = profile_path.join("sage.db").display().to_string();
    let settings_db = profile_path.join("settings.db").display().to_string();

    let storage_card = linear_card(palette).child(
        card_row()
            .gap(px(8.0))
            .child(meta_kv("Profile Directory", profile_dir, palette, &mono))
            .child(meta_kv("Workbench DB", db_path, palette, &mono))
            .child(meta_kv("Settings DB", settings_db, palette, &mono)),
    );

    let layout_row = setting_row(
        "Reset Workbench Layout",
        "Restore default sidebar widths, right pane state, and Agent view mode.",
        palette,
        action_button(
            "data-reset-layout",
            "Reset layout",
            IconName::Undo2,
            false,
            palette,
            cx.listener(|this, _, _, cx| this.reset_workbench_layout(cx)),
        ),
    );

    page(
        "Data",
        "Storage headroom, stale chat cleanup, archived chats, and workbench layout.",
        palette,
    )
    .child(render_storage_headroom_section(view, palette, cx))
    .child(render_stale_cleanup_card(view, palette, cx))
    .child(render_archived_chats_card(view, palette, cx))
    .child(section_with_right(
        "Profile Storage",
        "Local data files owned by this Sage profile.",
        copy_button(
            "data-copy-profile".to_owned(),
            "Copy path",
            copy_dir,
            "Copied profile directory path.",
            palette,
            cx,
        ),
        storage_card,
        palette,
    ))
    .child(rows_section(
        "Workbench Layout",
        "Reset saved pane widths and window view mode to defaults.",
        [layout_row],
        palette,
    ))
}

fn render_stale_cleanup_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let days = view.stale_cutoff_days;
    let busy = view.stale_busy;
    let export_busy = view.data_storage.export_busy;

    let pills = choice_pills(
        STALE_CUTOFF_OPTIONS,
        &days,
        palette,
        cx,
        |this, days, _, cx| {
            this.stale_cutoff_days = days;
            this.stale_preview_count = None;
            this.data_storage.cleanup_preview = None;
            this.data_storage.last_export = None;
            cx.notify();
        },
    );
    let preview_btn = if busy {
        busy_button("stale-preview-btn", "Checking…", palette)
    } else {
        action_button(
            "stale-preview-btn",
            "Preview",
            IconName::Search,
            busy || export_busy,
            palette,
            cx.listener(|this, _, _, cx| this.preview_stale_chats(cx)),
        )
    };
    let ask_row = setting_row(
        "Delete Old Chats",
        "Preview reclaimable quota, export a SHA-256 verified archive, and permanently remove old inactive chats. Pinned, running, and unsent-draft chats are kept.",
        palette,
        h_flex()
            .flex_wrap()
            .gap(px(8.0))
            .child(segmented_bar(palette).children(pills))
            .child(preview_btn),
    );
    let found_row = view.stale_preview_count.map(|count| {
        let preview = view.data_storage.cleanup_preview.as_ref();
        let headline = render_cleanup_preview_headline(days, count, palette);
        let export_btn = (count > 0).then(|| {
            if export_busy {
                busy_button("stale-export-archive", "Exporting…", palette)
            } else {
                action_button(
                    "stale-export-archive",
                    "Export archive…",
                    IconName::FolderOpen,
                    busy,
                    palette,
                    cx.listener(|this, _, _, cx| this.export_stale_chats_archive(cx)),
                )
            }
        });
        let delete = (count > 0).then(|| {
            let id = "stale-confirm-delete";
            if busy {
                return busy_button(id, "Deleting…", palette);
            }
            action_button(
                id,
                "Delete permanently",
                AssetIcon::Trash,
                export_busy,
                palette,
                cx.listener(|this, _, _, cx| this.execute_stale_cleanup(cx)),
            )
        });
        let dismiss = action_button(
            "stale-dismiss-preview",
            "Dismiss",
            IconName::Close,
            busy || export_busy,
            palette,
            cx.listener(|this, _, _, cx| {
                this.stale_preview_count = None;
                this.data_storage.cleanup_preview = None;
                cx.notify();
            }),
        );
        let mut row = card_row()
            .debug_selector(|| "stale-cleanup-preview".to_owned())
            .gap(px(6.0))
            .child(split_row(
                headline,
                buttons(export_btn.into_iter().chain(delete).chain([dismiss])),
            ));
        if count > 0
            && let Some(p) = preview
        {
            let logical = format!(
                "Frees {} roots · {} sessions · {} turns · {} items ({} logical) · {} external (images {}, mirrors {}, unshared blobs {}; {} shared blobs kept).",
                p.eligible_roots,
                p.sessions_freed,
                p.turns_freed,
                p.items_freed,
                format_mb(p.logical_bytes_freed),
                format_mb(p.total_external_bytes),
                format_mb(p.prompt_image_bytes),
                format_mb(p.reclaimable_mirror_bytes),
                format_mb(p.reclaimable_blob_bytes),
                p.shared_retained_blob_count,
            );
            row = row
                .child(muted_text(px(11.5), logical, palette))
                .child(muted_text(px(11.5), p.freelist_disclosure, palette));
        }
        if let Some(exp) = &view.data_storage.last_export {
            row = row.child(muted_text(
                px(12.0),
                format!(
                    "Verified export: {} archive(s), {} chats ({}) · SHA-256 {}… in {}",
                    exp.archive_count,
                    exp.total_chats,
                    format_mb(exp.total_bytes),
                    exp.first_sha256_prefix,
                    exp.output_dir
                ),
                palette,
            ));
        }
        row
    });
    rows_section(
        "Stale Chat Cleanup",
        "Inspect reclaimable storage, export verified archives, and prune old inactive threads.",
        [Some(ask_row), found_row].into_iter().flatten(),
        palette,
    )
}

fn render_cleanup_preview_headline(days: i64, count: u64, palette: SagePalette) -> Div {
    if count == 0 {
        return v_flex().min_w_0().child(muted_text(
            px(12.0),
            format!("No chats older than {days} days are eligible for cleanup."),
            palette,
        ));
    }
    let plural = if count == 1 { "" } else { "s" };
    let headline = format!(
        "Found {count} eligible chat{plural} older than {days} days. Pinned, running, and linked chats are kept."
    );
    v_flex()
        .min_w_0()
        .child(muted_text(px(12.0), headline, palette).text_color(palette.warning))
}

fn older_than(days: i64) -> AppResult<CleanupScope> {
    let now = sage_core::time::now_millis();
    stale_scope(now.saturating_sub(days.saturating_mul(DAY_MS)), now)
}

impl SettingsView {
    fn preview_stale_chats(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.stale_busy, true) {
            return;
        }
        let days = self.stale_cutoff_days;
        self.stale_task = self.in_background(
            cx,
            move |runtime| {
                let previews = runtime.preview_cleanup_across_projects(older_than(days)?)?;
                Ok::<_, sage_core::error::AppError>(AggregatedCleanupPreview::from_previews(
                    &previews,
                ))
            },
            |this, preview, cx| {
                this.stale_busy = false;
                match preview {
                    Ok(agg) => {
                        this.stale_preview_count = Some(agg.eligible_chats);
                        this.data_storage.cleanup_preview = Some(agg);
                    }
                    Err(err) => {
                        let msg = format!("Stale chat preview failed: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
            },
        );
    }

    fn export_stale_chats_archive(&mut self, cx: &mut Context<Self>) {
        if self.stale_busy || self.data_storage.export_busy {
            return;
        }
        let days = self.stale_cutoff_days;
        let picked = ask_for_path(
            true,
            "Choose folder for verified cleanup archive".into(),
            cx,
        );
        self.data_storage.export_task = Some(cx.spawn(async move |this, cx| {
            let folder = match picked.await {
                Ok(Some(folder)) => folder,
                Ok(None) => return,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        toast(&this.state, error.public_message(), true, cx)
                    });
                    return;
                }
            };
            let Ok(runtime) = this.update(cx, |this, cx| {
                this.data_storage.export_busy = true;
                cx.notify();
                this.state.read(cx).runtime.clone()
            }) else {
                return;
            };
            let out_label = folder.display().to_string();
            let exported = cx
                .background_executor()
                .spawn(async move {
                    runtime.export_cleanup_across_projects_verified(older_than(days)?, &folder)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.data_storage.export_busy = false;
                match exported {
                    Ok(exports) => {
                        let summary = VerifiedExportSummary::from_exports(&exports, out_label);
                        let msg = format!(
                            "Exported {} verified archive(s) ({} chats).",
                            summary.archive_count, summary.total_chats
                        );
                        this.data_storage.last_export = Some(summary);
                        toast(&this.state, msg, false, cx);
                    }
                    Err(err) => {
                        toast(
                            &this.state,
                            format!("Archive export failed: {err}"),
                            true,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn execute_stale_cleanup(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.stale_busy, true) {
            return;
        }
        let days = self.stale_cutoff_days;
        self.stale_task = self.in_background(
            cx,
            move |runtime| {
                runtime.clean_up_with_recovery(
                    older_than(days)?,
                    CleanupOptions {
                        skip_chats_with_unsent_work: true,
                    },
                )
            },
            |this, deleted, cx| {
                this.stale_busy = false;
                this.stale_preview_count = None;
                this.data_storage.cleanup_preview = None;
                match deleted {
                    Ok(deleted) => {
                        this.state.update(cx, |s, cx| {
                            s.forget_deleted_chats(HostId::Local, &deleted, cx)
                        });
                        let count = deleted.len();
                        let plural = if count == 1 { "" } else { "s" };
                        let msg = format!("Deleted {count} old chat{plural}.");
                        toast(&this.state, msg, false, cx);
                        this.refresh_data_storage(cx);
                        this.reload_settings_archived_pages(cx);
                    }
                    Err(err) => toast(&this.state, format!("Could not clean up: {err}"), true, cx),
                }
            },
        );
    }
}
