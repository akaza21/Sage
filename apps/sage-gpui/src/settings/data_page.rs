//! Data settings page: cross-platform profile storage paths (`Path::join`),
//! stale chat cleanup preview/delete, archived chats card, and layout reset.

use std::path::Path;

use gpui::{Context, Div, ParentElement, Styled, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex};
use sage_core::error::AppResult;
use sage_workbench_store::{CleanupScope, clean_up, stale_chat_count, stale_projects, stale_scope};

use super::SettingsView;
use super::data_ops::render_archived_chats_card;
use super::rows::{
    buttons, choice_pills, copy_button, muted_text, page, rows_section, section_with_right,
    split_row,
};
use super::ui::{action_button, card_row, linear_card, meta_kv, segmented_bar, setting_row};
use crate::theme::SagePalette;
use crate::ui::toast;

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
        "Local storage, stale chat cleanup, archived chats, and workbench layout.",
        palette,
    )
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
    .child(render_stale_cleanup_card(view, palette, cx))
    .child(render_archived_chats_card(view, palette, cx))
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

    let pills = choice_pills(
        STALE_CUTOFF_OPTIONS,
        &days,
        palette,
        cx,
        |this, days, _, cx| {
            this.stale_cutoff_days = days;
            this.stale_preview_count = None;
            cx.notify();
        },
    );
    let preview = action_button(
        "stale-preview-btn",
        if busy { "Checking…" } else { "Preview" },
        IconName::Delete,
        busy,
        palette,
        cx.listener(|this, _, _, cx| this.preview_stale_chats(cx)),
    );
    let ask_row = setting_row(
        "Delete Old Chats",
        "Preview and permanently remove inactive chats older than the chosen age. Pinned and running chats are always kept.",
        palette,
        h_flex()
            .flex_wrap()
            .gap(px(8.0))
            .child(segmented_bar(palette).children(pills))
            .child(preview),
    );
    let found_row = view.stale_preview_count.map(|count| {
        let found = match count {
            0 => muted_text(
                px(12.0),
                format!("No chats older than {days} days are eligible for cleanup."),
                palette,
            ),
            _ => {
                let plural = if count == 1 { "" } else { "s" };
                let found = format!("Found {count} stale chat{plural} older than {days} days. Pinned and running chats are kept.");
                muted_text(px(12.0), found, palette).text_color(palette.warning)
            }
        };
        let delete = (count > 0).then(|| {
            action_button(
                "stale-confirm-delete",
                if busy {
                    "Deleting…"
                } else {
                    "Delete permanently"
                },
                IconName::Delete,
                busy,
                palette,
                cx.listener(|this, _, _, cx| this.execute_stale_cleanup(cx)),
            )
        });
        let dismiss = action_button(
            "stale-dismiss-preview",
            "Dismiss",
            IconName::Close,
            busy,
            palette,
            cx.listener(|this, _, _, cx| {
                this.stale_preview_count = None;
                cx.notify();
            }),
        );
        card_row().child(split_row(found, buttons(delete.into_iter().chain([dismiss]))))
    });
    rows_section(
        "Stale Chat Cleanup",
        "Prune old inactive threads to keep local storage lean.",
        [Some(ask_row), found_row].into_iter().flatten(),
        palette,
    )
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
            move |runtime| stale_chat_count(runtime.database(), older_than(days)?),
            |this, count, cx| {
                this.stale_busy = false;
                match count {
                    Ok(count) => this.stale_preview_count = Some(count),
                    Err(err) => {
                        let msg = format!("Stale chat check failed: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
            },
        );
    }

    fn execute_stale_cleanup(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.stale_busy, true) {
            return;
        }
        let days = self.stale_cutoff_days;
        self.stale_task = self.in_background(
            cx,
            move |runtime| {
                let scope = older_than(days)?;
                let mut deleted = Vec::new();
                for project in stale_projects(runtime.database(), scope)? {
                    if let Ok(outcome) = clean_up(runtime.database(), &project, scope) {
                        deleted.extend(outcome.deleted);
                    }
                }
                AppResult::Ok(deleted)
            },
            |this, deleted, cx| {
                this.stale_busy = false;
                this.stale_preview_count = None;
                match deleted {
                    Ok(deleted) => {
                        this.state
                            .update(cx, |s, cx| s.forget_deleted_chats(&deleted, cx));
                        let count = deleted.len();
                        let plural = if count == 1 { "" } else { "s" };
                        let msg = format!("Deleted {count} old chat{plural}.");
                        toast(&this.state, msg, false, cx);
                    }
                    Err(err) => toast(&this.state, format!("Cleanup failed: {err}"), true, cx),
                }
            },
        );
    }
}
