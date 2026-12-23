//! Data settings page: cross-platform profile storage paths (`Path::join`),
//! stale chat cleanup preview/delete, archived chats card, and layout reset.

use std::path::Path;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_workbench_store::{DataCleanupStore, StaleChatStore, stale_scope};

use super::SettingsView;
use super::data_ops::render_archived_chats_card;
use super::ui::{
    SegmentSize, action_button, card_row, card_section, divider, linear_card, meta_kv,
    section_header, segment_pill, segmented_bar, setting_row, subsection_header_with_right,
};
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, toast};

const STALE_CUTOFF_OPTIONS: &[(i64, &str)] = &[(30, "30 days"), (90, "90 days"), (180, "180 days")];
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub(super) fn render_data(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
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

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Data",
            "Local storage, stale chat cleanup, archived chats, and workbench layout.",
            palette,
        ))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.0))
                .child(subsection_header_with_right(
                    "Profile Storage",
                    Some("Local data files owned by this Sage profile.".into()),
                    action_button(
                        "data-copy-profile",
                        "Copy path",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            copy_and_toast(
                                &this.state,
                                copy_dir.clone(),
                                "Copied profile directory path.",
                                cx,
                            );
                        }),
                    ),
                    palette,
                ))
                .child(storage_card),
        )
        .child(render_stale_cleanup_card(view, palette, cx))
        .child(render_archived_chats_card(view, palette, cx))
        .child(card_section(
            "Workbench Layout",
            Some("Reset saved pane widths and window view mode to defaults."),
            layout_card,
            palette,
        ))
        .into_any_element()
}

fn render_stale_cleanup_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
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
                .child(segmented_bar(palette).children(STALE_CUTOFF_OPTIONS.iter().map(
                    |(d, label)| {
                        let d_val = *d;
                        segment_pill(
                            format!("stale-cutoff-{d_val}"),
                            *label,
                            None,
                            days == d_val,
                            SegmentSize::Regular,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.stale_cutoff_days = d_val;
                                this.stale_preview_count = None;
                                cx.notify();
                            }),
                        )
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
                            div()
                                .text_size(px(12.0))
                                .text_color(if count > 0 {
                                    palette.warning
                                } else {
                                    palette.text_muted
                                })
                                .child(if count == 0 {
                                    format!(
                                        "No chats older than {days} days are eligible for cleanup."
                                    )
                                } else {
                                    format!(
                                        "Found {count} stale chat{} older than {days} days. Pinned and running chats are kept.",
                                        if count == 1 { "" } else { "s" }
                                    )
                                }),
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
    .into_any_element()
}

impl SettingsView {
    pub(super) fn preview_stale_chats(&mut self, cx: &mut Context<Self>) {
        if self.stale_busy {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        let days = self.stale_cutoff_days;
        self.stale_busy = true;
        cx.notify();
        self.stale_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let now = sage_core::time::now_millis();
                    let cutoff = now.saturating_sub(days.saturating_mul(DAY_MS));
                    let scope = stale_scope(cutoff, now).map_err(|e| e.to_string())?;
                    runtime
                        .database()
                        .stale_chat_count(scope)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.stale_busy = false;
                this.stale_task = None;
                match res {
                    Ok(count) => this.stale_preview_count = Some(count),
                    Err(err) => {
                        let msg = format!("Stale chat check failed: {err}");
                        toast(&this.state, msg, true, cx)
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn execute_stale_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.stale_busy {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        let days = self.stale_cutoff_days;
        self.stale_busy = true;
        cx.notify();
        self.stale_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let now = sage_core::time::now_millis();
                    let cutoff = now.saturating_sub(days.saturating_mul(DAY_MS));
                    let scope = stale_scope(cutoff, now).map_err(|e| e.to_string())?;
                    let projects = runtime
                        .database()
                        .stale_projects(scope)
                        .map_err(|e| e.to_string())?;
                    let mut deleted = Vec::new();
                    for project in projects {
                        if let Ok(outcome) = runtime.database().clean_up(&project, scope) {
                            deleted.extend(outcome.deleted);
                        }
                    }
                    Ok::<Vec<String>, String>(deleted)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.stale_busy = false;
                this.stale_task = None;
                this.stale_preview_count = None;
                match res {
                    Ok(deleted) => {
                        this.state.update(cx, |s, cx| {
                            for chat_id in &deleted {
                                s.purge_chat_ephemeral_state(chat_id, cx);
                            }
                            s.reload_bootstrap();
                            cx.notify();
                        });
                        let deleted = deleted.len();
                        let msg = format!(
                            "Deleted {deleted} old chat{}.",
                            if deleted == 1 { "" } else { "s" }
                        );
                        toast(&this.state, msg, false, cx);
                    }
                    Err(err) => toast(&this.state, format!("Cleanup failed: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
