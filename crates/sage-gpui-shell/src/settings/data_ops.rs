//! Keyset-paged Archived chats card and off-UI-thread restore/delete actions for `settings/data_page.rs` (`#1426`).

use std::collections::HashSet;

use gpui::{Context, Div, ParentElement, Styled as _, px};
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ThreadSummaryCursor;
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;

use super::SettingsView;
use super::rows::{
    buttons, choice_pills, count_badge, delete_button, item_row, muted_text, note_row, rows_card,
    section_with_right, split_row, title_and_detail, wrapped_pills,
};
use super::ui::{action_button, card_row};
use sage_domain::chat::display_chat_title;
use sage_gpui_chat::agent::{archived_place, confirm_delete_label, deleted_message};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

const ARCHIVED_PAGE_SIZE: usize = 50;
const NO_PROJECT: &str = "Chats without a project";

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
) -> Div {
    let state = view.state.read(cx);
    let mut scopes: Vec<(Option<String>, String)> = vec![(None, "All".to_owned())];
    for project in &state.projects {
        scopes.push((Some(project.id.clone()), project.name.clone()));
    }
    for group in &state.unscoped_chats {
        scopes.push((Some(group.id.clone()), NO_PROJECT.to_owned()));
    }

    let ds = &view.data_storage;
    let shown: Vec<ArchivedRow> = ds
        .archived_items
        .iter()
        .map(|item| ArchivedRow {
            project_id: item.project_id.clone(),
            project_name: item
                .project_name
                .as_deref()
                .filter(|n| !n.is_empty())
                .unwrap_or(NO_PROJECT)
                .to_owned(),
            chat_id: item.summary.id.clone(),
            title: display_chat_title(&item.summary.title),
            other_chats: item.summary.other_chats,
        })
        .collect();
    let loaded_count = shown.len();
    let total = ds.archived_total.max(loaded_count as u64);

    let mut rows = Vec::new();
    if scopes.len() > 1 {
        let chosen = &view.archived_scope;
        let choices = scopes
            .into_iter()
            .enumerate()
            .map(|(idx, (id, label))| (format!("arch-scope-{idx}"), label, id));
        rows.push(card_row().child(wrapped_pills(choice_pills(
            choices,
            chosen,
            palette,
            cx,
            |this, scope, _, cx| {
                this.archived_scope = scope;
                this.archived_page = 0;
                this.confirming = None;
                this.reload_settings_archived_pages(cx);
            },
        ))));
    }
    if loaded_count == 0 {
        let note = if ds.archived_loading {
            "Loading archived chats…"
        } else {
            "No archived chats in this scope."
        };
        rows.push(note_row(note, palette));
    }
    rows.extend(
        shown
            .into_iter()
            .map(|row| render_archived_row(row, view, palette, cx)),
    );

    if ds.archived_cursor.is_some() {
        let shown_text = format!("Showing {loaded_count} of {total} archived chats");
        let load_more = action_button(
            "arch-load-more",
            if ds.archived_loading {
                "Loading…"
            } else {
                "Load more"
            },
            IconName::ChevronDown,
            ds.archived_loading,
            palette,
            cx.listener(|this, _, _, cx| this.load_more_settings_archived(cx)),
        );
        rows.push(card_row().child(split_row(
            muted_text(px(12.0), shown_text, palette),
            buttons([load_more]),
        )));
    }

    section_with_right(
        "Archived Chats",
        "Restore archived conversations to your sidebar or delete them permanently.",
        count_badge(format!("{total} archived"), palette),
        rows_card(rows, palette),
        palette,
    )
}

fn render_archived_row(
    row: ArchivedRow,
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let busy = view.archived_busy;
    let place = archived_place(&row.project_name, row.other_chats);
    let title = match row.title.trim() {
        "" => "Untitled chat".to_owned(),
        _ => row.title,
    };
    let (project_id, chat_id) = (row.project_id.clone(), row.chat_id.clone());
    let restore = action_button(
        format!("arch-unarchive-{chat_id}"),
        "Unarchive",
        AssetIcon::ArchiveRestore,
        busy,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.unarchive_chat_from_settings(project_id.clone(), chat_id.clone(), cx);
        }),
    );
    let delete = delete_button(
        view,
        format!("arch-del-{}", row.chat_id),
        ("Delete", confirm_delete_label(row.other_chats)),
        busy,
        palette,
        cx,
        move |this, cx| {
            this.delete_archived_chat_from_settings(
                row.project_id.clone(),
                row.chat_id.clone(),
                cx,
            );
        },
    );
    item_row(
        title_and_detail(
            title,
            muted_text(px(12.0), place, palette).truncate(),
            palette,
        ),
        h_flex().child(restore).child(delete),
    )
}

impl SettingsView {
    pub(super) fn ensure_settings_archived_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.data_storage.archived_loaded && !self.data_storage.archived_loading {
            self.reload_settings_archived_pages(cx);
        }
    }

    pub(super) fn reload_settings_archived_pages(&mut self, cx: &mut Context<Self>) {
        self.data_storage.archived_load_gen = self.data_storage.archived_load_gen.wrapping_add(1);
        self.data_storage.archived_cursor = None;
        self.data_storage.archived_loading = false;
        self.data_storage.archived_load_task = None;
        self.fetch_settings_archived_page(None, false, cx);
    }

    fn load_more_settings_archived(&mut self, cx: &mut Context<Self>) {
        if self.data_storage.archived_loading {
            return;
        }
        let Some(cursor) = self.data_storage.archived_cursor.clone() else {
            return;
        };
        self.fetch_settings_archived_page(Some(cursor), true, cx);
    }

    fn fetch_settings_archived_page(
        &mut self,
        cursor: Option<ThreadSummaryCursor>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = self.data_storage.archived_load_gen;
        let project_id = self.archived_scope.clone();
        let host_id = self.state.read(cx).active_host_id();
        self.data_storage.archived_loading = true;
        self.data_storage.archived_load_task = self.in_background(
            cx,
            move |runtime| {
                runtime.page_archived_threads_for_host(
                    host_id,
                    project_id.as_deref(),
                    None,
                    cursor,
                    ARCHIVED_PAGE_SIZE,
                )
            },
            move |this, res, _| {
                if this.data_storage.archived_load_gen != generation {
                    return;
                }
                this.data_storage.archived_loading = false;
                this.data_storage.archived_loaded = true;
                if let Ok(page) = res {
                    this.data_storage.archived_total = page.total_roots;
                    this.data_storage.archived_cursor = page.next_cursor;
                    if append {
                        let existing: HashSet<String> = this
                            .data_storage
                            .archived_items
                            .iter()
                            .map(|item| item.summary.id.clone())
                            .collect();
                        for item in page.items {
                            if !existing.contains(&item.summary.id) {
                                this.data_storage.archived_items.push(item);
                            }
                        }
                    } else {
                        this.data_storage.archived_items = page.items;
                    }
                }
            },
        );
    }

    pub(super) fn unarchive_chat_from_settings(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.state.read(cx).runtime.host_for_project(&project_id);
        self.run_archived_op(
            host_id,
            move |rt| rt.restore_chat(&project_id, &chat_id).map(|()| Vec::new()),
            |_| "Chat unarchived.".to_owned(),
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
        let host_id = self.state.read(cx).runtime.host_for_project(&project_id);
        self.run_archived_op(
            host_id,
            move |rt| rt.delete_archived_chat(&project_id, &chat_id),
            deleted_message,
            "Delete failed",
            cx,
        );
    }

    fn run_archived_op(
        &mut self,
        host_id: HostId,
        work: impl FnOnce(sage_gpui_core::runtime::BackendRuntime) -> AppResult<Vec<String>>
        + Send
        + 'static,
        done_message: fn(usize) -> String,
        err_prefix: &'static str,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.archived_busy, true) {
            return;
        }
        self.confirming = None;
        self.archived_task = self.in_background(cx, work, move |this, res, cx| {
            this.archived_busy = false;
            let deleted = res.as_deref().unwrap_or_default();
            this.state
                .update(cx, |s, cx| s.forget_deleted_chats(host_id, deleted, cx));
            match &res {
                Ok(deleted) => {
                    toast(&this.state, done_message(deleted.len()), false, cx);
                    this.reload_settings_archived_pages(cx);
                    this.refresh_data_storage(cx);
                }
                Err(err) => toast(
                    &this.state,
                    format!("{err_prefix}. {}", err.public_message()),
                    true,
                    cx,
                ),
            }
        });
    }
}
