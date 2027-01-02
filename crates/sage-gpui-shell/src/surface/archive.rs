//! Keyset-paged Archived threads page in Surface (`#1426`).

#[path = "archive_rows.rs"]
mod rows;

use std::collections::HashMap;
use std::ops::Range;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, Styled as _, Subscription,
    Task, Window, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ThreadSummaryCursor;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_workbench_store::ArchivedThreadSummaryItem;

use self::rows::{
    ArchivedChat, ArchivedFetchPlan, RemoteArchivedHostPage, append_unique_archived,
    build_archived_rows, collect_remote_fetch_targets, matching_local_project_ids,
    run_archived_fetch,
};
use super::host_filter::{HostChoice, HostFilter, HostFiltered};
use super::page::{page_column, page_frame, page_note, row_text, search_field};
use super::page_keyboard::keep_keyboard;
use super::row_list::{ListPage, RowList};
use super::threads::Inputs;
use sage_gpui_chat::agent::{delete_archived_chat_confirmed, restore_archived_chat};
use sage_gpui_core::state::{SettingsSection, SurfacePage, WorkbenchState};
use sage_gpui_core::ui::{action_button, confirm_buttons, words};

const ROW_PX: f32 = 67.0;
const ARCHIVED_PAGE_SIZE: usize = 50;
const LOAD_MORE_LOOKAHEAD: usize = 8;

pub(super) struct ArchivePage {
    state: Entity<WorkbenchState>,
    local_items: Vec<ArchivedThreadSummaryItem>,
    local_cursor: Option<ThreadSummaryCursor>,
    local_total: u64,
    remote_pages: HashMap<HostInstanceId, RemoteArchivedHostPage>,
    loading_more: bool,
    load_gen: u64,
    load_task: Option<Task<()>>,
    chats: Vec<ArchivedChat>,
    drawn_from: Option<(Inputs, u64)>,
    host: HostChoice,
    search: Entity<InputState>,
    deleting: Option<String>,
    list: RowList,
    _subscriptions: [Subscription; 2],
}

impl ArchivePage {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search archived threads…"));
        let _subscriptions = [
            cx.observe(&state, |this, _, cx| this.sync(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.deleting = None;
                    this.reload_pages(cx);
                }
            }),
        ];
        let mut page = Self {
            state,
            local_items: Vec::new(),
            local_cursor: None,
            local_total: 0,
            remote_pages: HashMap::new(),
            loading_more: false,
            load_gen: 0,
            load_task: None,
            chats: Vec::new(),
            drawn_from: None,
            host: HostChoice::default(),
            search,
            deleting: None,
            list: RowList::new(cx),
            _subscriptions,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let (showing, opened) = self.track_showing(cx);
        if opened {
            self.deleting = None;
        }
        if !showing {
            return;
        }
        let state = self.state.read(cx);
        let is_current = self.drawn_from.as_ref().is_some_and(|(inputs, revision)| {
            *revision == state.rail_revision && inputs.still_match(state)
        });
        if opened || !is_current {
            self.reload_pages(cx);
        }
    }

    fn has_more_pages(&self) -> bool {
        self.local_cursor.is_some() || self.remote_pages.values().any(|p| p.next_cursor.is_some())
    }

    fn total_archived_roots(&self) -> u64 {
        let remote: u64 = self.remote_pages.values().map(|p| p.total_roots).sum();
        self.local_total.saturating_add(remote)
    }

    fn reload_pages(&mut self, cx: &mut Context<Self>) {
        self.load_gen = self.load_gen.wrapping_add(1);
        self.local_cursor = None;
        self.remote_pages.clear();
        self.loading_more = false;
        self.load_task = None;
        if !self.host.shown.shows(HostId::Local) {
            self.local_items.clear();
            self.local_total = 0;
        }
        self.fetch_pages(false, cx);
        self.rebuild(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_more || !self.has_more_pages() {
            return;
        }
        self.fetch_pages(true, cx);
    }

    fn fetch_pages(&mut self, append: bool, cx: &mut Context<Self>) {
        let generation = self.load_gen;
        let query = self.search.read(cx).value().trim().to_owned();
        let plan = {
            let state = self.state.read(cx);
            let fetch_local =
                self.host.shown.shows(HostId::Local) && (!append || self.local_cursor.is_some());
            ArchivedFetchPlan {
                runtime: state.runtime.clone(),
                fetch_local,
                local_projects: if fetch_local {
                    matching_local_project_ids(state, &query)
                } else {
                    Vec::new()
                },
                local_cursor: append.then(|| self.local_cursor.clone()).flatten(),
                remote_targets: collect_remote_fetch_targets(
                    state,
                    self.host.shown,
                    &self.remote_pages,
                    append,
                ),
                query: (!query.is_empty()).then_some(query),
                page_size: ARCHIVED_PAGE_SIZE,
            }
        };
        if !plan.fetch_local && plan.remote_targets.is_empty() {
            return;
        }
        self.loading_more = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let (local, remotes) = cx
                .background_executor()
                .spawn(async move { run_archived_fetch(plan) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.load_gen != generation {
                    return;
                }
                this.loading_more = false;
                this.load_task = None;
                let mut changed = false;
                if let Some(Ok(page)) = local {
                    this.local_total = page.total_roots;
                    this.local_cursor = page.next_cursor;
                    append_unique_archived(&mut this.local_items, page.items, append);
                    changed = true;
                }
                for (iid, page) in remotes {
                    if let Ok(page) = page {
                        let entry = this.remote_pages.entry(iid).or_default();
                        entry.total_roots = page.total_roots;
                        entry.next_cursor = page.next_cursor;
                        entry.paged = true;
                        append_unique_archived(&mut entry.items, page.items, append);
                        changed = true;
                    }
                }
                if changed {
                    this.rebuild(cx);
                }
                cx.notify();
            });
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some((Inputs::capture(state), state.rail_revision));
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.chats = build_archived_rows(
            state,
            self.host.shown,
            &self.local_items,
            &self.remote_pages,
            &query,
        );
        let keys: Vec<_> = self.chats.iter().map(|chat| chat.id.clone()).collect();
        self.set_rows(keys.into_iter().map(|key| (Some(key), ROW_PX)), cx);
    }

    fn set_deleting(&mut self, chat_id: Option<String>, cx: &mut Context<Self>) {
        self.deleting = chat_id;
        self.take_keyboard(cx);
    }

    fn on_escape(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" {
            return;
        }
        if self.deleting.is_some() {
            self.set_deleting(None, cx);
        } else if self.search.focus_handle(cx).is_focused(window) {
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.take_keyboard(cx);
            self.reload_pages(cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }
}

impl ListPage for ArchivePage {
    const PAGE: SurfacePage = SurfacePage::Archive;

    fn state(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn list(&self) -> &RowList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut RowList {
        &mut self.list
    }

    fn open(&mut self, _: &str, _: &mut Context<Self>) {}

    fn has_menu(&self, _: &str) -> bool {
        false
    }

    fn rows_drawn(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if !self.chats.is_empty()
            && self.has_more_pages()
            && !self.loading_more
            && range.end + LOAD_MORE_LOOKAHEAD >= self.chats.len()
        {
            let page = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = page.update(cx, |this, cx| this.load_more(cx));
            });
        }
    }

    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let palette = self.state.read(cx).palette();
        let chat = &self.chats[index];
        let (id, project_id) = (chat.id.clone(), chat.project_id.clone());
        let host_id = chat.host_id;
        let row = self
            .row(&chat.id, chat.title.clone(), ROW_PX, window, cx)
            .child(row_text(chat.title.clone(), chat.place.clone(), &palette));
        if self.deleting.as_ref() == Some(&chat.id) {
            let (cancel, page, state) = (cx.weak_entity(), cx.weak_entity(), self.state.clone());
            return row
                .child(confirm_buttons(
                    &format!("archive-delete-{id}"),
                    chat.delete_label.clone(),
                    palette,
                    None,
                    move |_, cx| {
                        let _ = cancel.update(cx, |this, cx| this.set_deleting(None, cx));
                    },
                    move |_, cx| {
                        delete_archived_chat_confirmed(&state, host_id, &project_id, &id, cx);
                        let _ = page.update(cx, |this, cx| this.set_deleting(None, cx));
                    },
                ))
                .into_any_element();
        }
        let delete_id = id.clone();
        row.child(self.row_button(
            &chat.id,
            "restore",
            AssetIcon::ArchiveRestore,
            "Restore chat",
            cx,
            move |this, cx| restore_archived_chat(&this.state, host_id, &project_id, &id, cx),
        ))
        .child(
            self.row_button(
                &chat.id,
                "delete",
                AssetIcon::Trash,
                "Delete permanently",
                cx,
                move |this, cx| this.set_deleting(Some(delete_id.clone()), cx),
            )
            .text_color(palette.danger),
        )
        .into_any_element()
    }
}

impl HostFiltered for ArchivePage {
    const HOST_BUTTON: &str = "archive-host";

    fn host_choice(&self) -> &HostChoice {
        &self.host
    }

    fn show_host(&mut self, shown: HostFilter, cx: &mut Context<Self>) {
        self.host.shown = shown;
        self.deleting = None;
        self.reload_pages(cx);
    }
}

impl Render for ArchivePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        let palette = self.state.read(cx).palette();
        let state = self.state.clone();
        let cleanup = action_button(
            "archive-cleanup",
            "Bulk cleanup in Settings…",
            IconName::Settings,
            false,
            palette,
            move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.open_settings_section(SettingsSection::Data, cx);
                });
            },
        );
        let tools = h_flex()
            .mt(px(20.0))
            .mb(px(12.0))
            .gap(px(12.0))
            .justify_between()
            .child(search_field(&self.search, palette))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .children(self.render_host_button(false, cx))
                    .child(cleanup),
            );
        let none = (self.chats.is_empty() && !self.loading_more).then(|| {
            let shows_all = self.host.shown == HostFilter::All;
            if shows_all && self.search.read(cx).value().trim().is_empty() {
                "No archived threads."
            } else {
                "No archived threads match."
            }
        });
        let footer = self.has_more_pages().then(|| {
            let shown_count = self.chats.len();
            let total = self.total_archived_roots().max(shown_count as u64);
            page_column(
                h_flex()
                    .h(px(44.0))
                    .justify_between()
                    .items_center()
                    .child(words(
                        12.0,
                        palette.text_muted,
                        format!("Showing {shown_count} of {total} archived threads"),
                    ))
                    .child(action_button(
                        "archive-load-more",
                        if self.loading_more {
                            "Loading…"
                        } else {
                            "Load more"
                        },
                        IconName::ChevronDown,
                        self.loading_more,
                        palette,
                        cx.listener(|this, _, _, cx| this.load_more(cx)),
                    )),
            )
            .flex_shrink_0()
        });
        let menu = self.render_host_menu(window, cx);
        page_frame("archive", "Archived threads", None::<Icon>, palette)
            .on_key_down(cx.listener(Self::on_escape))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(keep_keyboard))
            .child(page_column(tools).flex_shrink_0())
            .children(none.map(|line| page_column(page_note(line, palette)).flex_shrink_0()))
            .child(self.render_list("surface-archive", "Archived threads", menu, cx))
            .children(footer)
    }
}
