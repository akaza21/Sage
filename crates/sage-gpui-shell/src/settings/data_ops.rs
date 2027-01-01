//! Archived chats card and off-UI-thread restore/delete actions for `settings/data_page.rs`.

use gpui::{ClickEvent, Context, Div, ParentElement, Styled as _, px};
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::error::AppResult;
use sage_domain::chat::ArchivedChatSummary;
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
const NO_PROJECT_SCOPE: &str = "__unscoped__";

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
    let archived_in = |id: &str, name: &str, chats: &[ArchivedChatSummary]| -> Vec<ArchivedRow> {
        let row = |chat: &ArchivedChatSummary| ArchivedRow {
            project_id: id.to_owned(),
            project_name: name.to_owned(),
            chat_id: chat.id.clone(),
            title: display_chat_title(&chat.title),
            other_chats: chat.other_chats,
        };
        chats.iter().map(row).collect()
    };
    let mut scopes = vec![(None, "All".to_owned())];
    let mut archived = Vec::new();
    for project in &state.projects {
        let chats = archived_in(&project.id, &project.name, &project.rail_archived);
        if !chats.is_empty() {
            let scope = Some(project.id.clone());
            scopes.push((scope.clone(), project.name.clone()));
            archived.push((scope, chats));
        }
    }
    let unscoped: Vec<_> = (state.unscoped_chats.iter())
        .flat_map(|group| archived_in(&group.id, NO_PROJECT, &group.rail_archived))
        .collect();
    if !unscoped.is_empty() {
        let scope = Some(NO_PROJECT_SCOPE.to_owned());
        scopes.push((scope.clone(), NO_PROJECT.to_owned()));
        archived.push((scope, unscoped));
    }
    let chosen = &view.archived_scope;
    archived.retain(|(scope, _)| chosen.is_none() || scope == chosen);
    let shown: Vec<_> = archived.into_iter().flat_map(|(_, chats)| chats).collect();
    let total = shown.len();
    let total_pages = total.div_ceil(ARCHIVED_PAGE_SIZE).max(1);
    let page = view.archived_page.min(total_pages - 1);

    let mut rows = Vec::new();
    if scopes.len() > 1 {
        let choices = (scopes.into_iter().enumerate())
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
                cx.notify();
            },
        ))));
    }
    if total == 0 {
        rows.push(note_row("No archived chats in this scope.", palette));
    }
    let on_page = (shown.into_iter())
        .skip(page * ARCHIVED_PAGE_SIZE)
        .take(ARCHIVED_PAGE_SIZE);
    rows.extend(on_page.map(|row| render_archived_row(row, view, palette, cx)));

    if total_pages > 1 {
        let turn = |id, label, icon, disabled, to: usize| {
            let on_click = cx.listener(move |this: &mut SettingsView, _: &ClickEvent, _, cx| {
                this.archived_page = to;
                this.confirming = None;
                cx.notify();
            });
            action_button(id, label, icon, disabled, palette, on_click)
        };
        let shown = format!("Page {} of {total_pages}", page + 1);
        let turns = [
            turn(
                "arch-prev",
                "Previous",
                IconName::ChevronLeft,
                page == 0,
                page.saturating_sub(1),
            ),
            turn(
                "arch-next",
                "Next",
                IconName::ChevronRight,
                page + 1 >= total_pages,
                page + 1,
            ),
        ];
        let shown = muted_text(px(12.0), shown, palette);
        rows.push(card_row().child(split_row(shown, buttons(turns))));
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
                Ok(deleted) => toast(&this.state, done_message(deleted.len()), false, cx),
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
