//! Data settings page: cross-platform profile storage paths (`Path::join`),
//! stale chat cleanup preview/delete, archived chats card, and layout reset.

use std::path::Path;

use gpui::{Context, Div, ParentElement, Styled, prelude::FluentBuilder, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex};
use sage_core::error::AppResult;
use sage_workbench_store::{CleanupScope, DataCleanupStore, StaleChatStore, stale_scope};

use super::SettingsView;
use super::data_ops::render_archived_chats_card;
use super::rows::{choice_pills, muted_text, page, section_with_right};
use super::ui::{
    action_button, card_row, card_section, divider, linear_card, meta_kv, segmented_bar,
    setting_row,
};
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, toast};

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

    let layout_card = linear_card(palette).child(setting_row(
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
    ));

    page(
        "Data",
        "Local storage, stale chat cleanup, archived chats, and workbench layout.",
        palette,
    )
    .child(section_with_right(
        "Profile Storage",
        "Local data files owned by this Sage profile.",
        action_button(
            "data-copy-profile",
            "Copy path",
            IconName::Copy,
            false,
            palette,
            cx.listener(move |this, _, _, cx| {
                let told = "Copied profile directory path.";
                copy_and_toast(&this.state, copy_dir.clone(), told, cx);
            }),
        ),
        storage_card,
        palette,
    ))
    .child(render_stale_cleanup_card(view, palette, cx))
    .child(render_archived_chats_card(view, palette, cx))
    .child(card_section(
        "Workbench Layout",
        Some("Reset saved pane widths and window view mode to defaults."),
        layout_card,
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

    let card = linear_card(palette)
        .child(setting_row(
            "Delete Old Chats",
            "Preview and permanently remove inactive chats older than the chosen age. Pinned and running chats are always kept.",
            palette,
            h_flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(segmented_bar(palette).children(choice_pills(
                    STALE_CUTOFF_OPTIONS,
                    &days,
                    palette,
                    cx,
                    |this, days, _, cx| {
                        this.stale_cutoff_days = days;
                        this.stale_preview_count = None;
                        cx.notify();
                    },
                )))
                .child(action_button(
                    "stale-preview-btn",
                    if busy { "Checking…" } else { "Preview" },
                    IconName::Delete,
                    busy,
                    palette,
                    cx.listener(|this, _, _, cx| this.preview_stale_chats(cx)),
                )),
        ))
        .when_some(view.stale_preview_count, |card, count| {
            card.child(divider(palette)).child(
                card_row().child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            muted_text(
                                px(12.0),
                                if count == 0 {
                                    format!(
                                        "No chats older than {days} days are eligible for cleanup."
                                    )
                                } else {
                                    format!(
                                        "Found {count} stale chat{} older than {days} days. Pinned and running chats are kept.",
                                        if count == 1 { "" } else { "s" }
                                    )
                                },
                                palette,
                            )
                            .when(count > 0, |text| text.text_color(palette.warning)),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(count > 0, |row| {
                                    row.child(action_button(
                                        "stale-confirm-delete",
                                        if busy { "Deleting…" } else { "Delete permanently" },
                                        IconName::Delete,
                                        busy,
                                        palette,
                                        cx.listener(|this, _, _, cx| this.execute_stale_cleanup(cx)),
                                    ))
                                })
                                .child(action_button(
                                    "stale-dismiss-preview",
                                    "Dismiss",
                                    IconName::Close,
                                    busy,
                                    palette,
                                    cx.listener(|this, _, _, cx| {
                                        this.stale_preview_count = None;
                                        cx.notify();
                                    }),
                                )),
                        ),
                ),
            )
        });

    card_section(
        "Stale Chat Cleanup",
        Some("Prune old inactive threads to keep local storage lean."),
        card,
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
            move |runtime| runtime.database().stale_chat_count(older_than(days)?),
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
                for project in runtime.database().stale_projects(scope)? {
                    if let Ok(outcome) = runtime.database().clean_up(&project, scope) {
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
