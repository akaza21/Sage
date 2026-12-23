//! Archived chats card and off-UI-thread restore/delete actions for `settings/data_page.rs`.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use super::SettingsView;
use super::ui::{
    SegmentSize, action_button, card_row, divider, linear_card, segment_pill, status_badge,
    subsection_header_with_right,
};
use crate::agent::archived_place;
use crate::theme::SagePalette;
use crate::ui::toast;

const ARCHIVED_PAGE_SIZE: usize = 50;

struct ArchivedRow {
    project_id: String,
    project_name: String,
    chat_id: String,
    title: String,
    other_chats: usize,
}

pub(super) fn render_archived_chats_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (scopes, all_rows) = {
        let s = view.state.read(cx);
        let mut scopes: Vec<(Option<String>, String)> = vec![(None, "All".to_owned())];
        let mut rows = Vec::new();
        for p in &s.projects {
            if !p.rail_archived.is_empty() {
                scopes.push((Some(p.id.clone()), p.name.clone()));
                for chat in &p.rail_archived {
                    rows.push(ArchivedRow {
                        project_id: p.id.clone(),
                        project_name: p.name.clone(),
                        chat_id: chat.id.clone(),
                        title: chat.title.clone(),
                        other_chats: chat.other_chats,
                    });
                }
            }
        }
        let mut has_unscoped = false;
        for u in &s.unscoped_chats {
            for chat in &u.rail_archived {
                has_unscoped = true;
                rows.push(ArchivedRow {
                    project_id: u.id.clone(),
                    project_name: "Chats without a project".to_owned(),
                    chat_id: chat.id.clone(),
                    title: chat.title.clone(),
                    other_chats: chat.other_chats,
                });
            }
        }
        if has_unscoped {
            scopes.push((
                Some("__unscoped__".to_owned()),
                "Chats without a project".to_owned(),
            ));
        }
        (scopes, rows)
    };

    let filtered: Vec<ArchivedRow> = all_rows
        .into_iter()
        .filter(|row| match view.archived_scope.as_deref() {
            None => true,
            Some("__unscoped__") => row.project_name == "Chats without a project",
            Some(pid) => row.project_id == pid,
        })
        .collect();
    let total = filtered.len();
    let total_pages = total.div_ceil(ARCHIVED_PAGE_SIZE).max(1);
    let page = view.archived_page.min(total_pages - 1);
    let start = page * ARCHIVED_PAGE_SIZE;
    let slice: Vec<ArchivedRow> = filtered
        .into_iter()
        .skip(start)
        .take(ARCHIVED_PAGE_SIZE)
        .collect();
    let busy = view.archived_busy;

    let mut card = linear_card(palette)
        .when(scopes.len() > 1, |card| {
            card.child(card_row().child(h_flex().flex_wrap().gap(px(4.0)).children(
                scopes.into_iter().enumerate().map(|(idx, (id, label))| {
                    let active = view.archived_scope == id;
                    segment_pill(
                        format!("arch-scope-{idx}"),
                        label,
                        None,
                        active,
                        SegmentSize::Regular,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.archived_scope = id.clone();
                            this.archived_page = 0;
                            this.confirm_delete_archived = None;
                            cx.notify();
                        }),
                    )
                }),
            )))
            .child(divider(palette))
        })
        .when(slice.is_empty(), |card| {
            card.child(
                card_row().child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_muted)
                        .child("No archived chats in this scope."),
                ),
            )
        });

    for (idx, row) in slice.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(divider(palette));
        }
        card = card.child(render_archived_row(row, page, idx, view, busy, palette, cx));
    }

    if total_pages > 1 {
        card = card.child(divider(palette)).child(
            card_row().child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(format!("Page {} of {total_pages}", page + 1)),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .child(action_button(
                                "arch-prev",
                                "Previous",
                                IconName::ChevronLeft,
                                page == 0,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.archived_page = this.archived_page.saturating_sub(1);
                                    cx.notify();
                                }),
                            ))
                            .child(action_button(
                                "arch-next",
                                "Next",
                                IconName::ChevronRight,
                                page + 1 >= total_pages,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.archived_page =
                                        (this.archived_page + 1).min(total_pages - 1);
                                    cx.notify();
                                }),
                            )),
                    ),
            ),
        );
    }

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header_with_right(
            "Archived Chats",
            Some(
                "Restore archived conversations to your sidebar or delete them permanently.".into(),
            ),
            status_badge(
                format!("{total} archived"),
                palette.row_selected,
                palette.text_secondary,
            ),
            palette,
        ))
        .child(card)
        .into_any_element()
}

fn render_archived_row(
    row: ArchivedRow,
    page: usize,
    idx: usize,
    view: &SettingsView,
    busy: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let pid_restore = row.project_id.clone();
    let cid_restore = row.chat_id.clone();
    let pid_del = row.project_id.clone();
    let cid_del = row.chat_id.clone();
    let confirming = view.confirm_delete_archived.as_ref()
        == Some(&(row.project_id.clone(), row.chat_id.clone()));

    h_flex()
        .id(SharedString::from(format!("arch-row-{page}-{idx}")))
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(if row.title.trim().is_empty() {
                            "Untitled chat".to_owned()
                        } else {
                            row.title
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .truncate()
                        .child(archived_place(&row.project_name, row.other_chats)),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(action_button(
                    format!("arch-unarchive-{page}-{idx}"),
                    "Unarchive",
                    IconName::Undo2,
                    busy,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.unarchive_chat_from_settings(
                            pid_restore.clone(),
                            cid_restore.clone(),
                            cx,
                        );
                    }),
                ))
                .when(!confirming, |r| {
                    let pid_ask = pid_del.clone();
                    let cid_ask = cid_del.clone();
                    r.child(action_button(
                        format!("arch-del-{page}-{idx}"),
                        "Delete",
                        IconName::Delete,
                        busy,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.confirm_delete_archived = Some((pid_ask.clone(), cid_ask.clone()));
                            cx.notify();
                        }),
                    ))
                })
                .when(confirming, |r| {
                    r.child(action_button(
                        format!("arch-del-ok-{page}-{idx}"),
                        "Confirm delete",
                        IconName::Delete,
                        busy,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.delete_archived_chat_from_settings(
                                pid_del.clone(),
                                cid_del.clone(),
                                cx,
                            );
                        }),
                    ))
                    .child(action_button(
                        format!("arch-del-no-{page}-{idx}"),
                        "Cancel",
                        IconName::Close,
                        busy,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.confirm_delete_archived = None;
                            cx.notify();
                        }),
                    ))
                }),
        )
        .into_any_element()
}

impl SettingsView {
    pub(super) fn unarchive_chat_from_settings(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        self.run_archived_op(
            None,
            move |rt| {
                rt.restore_chat(&project_id, &chat_id)
                    .map_err(|e| e.to_string())
            },
            "Chat unarchived.",
            "Unarchive failed",
            cx,
        );
    }

    pub(super) fn delete_archived_chat_from_settings(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        self.run_archived_op(
            Some(chat_id.clone()),
            move |rt| {
                rt.delete_archived_chat(&project_id, &chat_id)
                    .map_err(|e| e.to_string())
            },
            "Archived chat deleted permanently.",
            "Delete failed",
            cx,
        );
    }

    fn run_archived_op(
        &mut self,
        deleted_chat_id: Option<String>,
        work: impl FnOnce(crate::runtime::BackendRuntime) -> Result<(), String> + Send + 'static,
        ok_msg: &'static str,
        err_prefix: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.archived_busy {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        self.archived_busy = true;
        self.confirm_delete_archived = None;
        cx.notify();
        self.archived_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { work(runtime) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.archived_busy = false;
                this.archived_task = None;
                match res {
                    Ok(()) => {
                        this.state.update(cx, |s, cx| {
                            if let Some(chat_id) = &deleted_chat_id {
                                s.purge_chat_ephemeral_state(chat_id, cx);
                            }
                            s.reload_bootstrap();
                            cx.notify();
                        });
                        toast(&this.state, ok_msg, false, cx);
                    }
                    Err(err) => toast(&this.state, format!("{err_prefix}: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
