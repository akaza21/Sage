use std::cmp::Reverse;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::HostId;

use super::host_filter::{HostChoice, HostFilter, HostFiltered};
use super::page::{page_column, page_frame, page_note, row_text, search_field};
use super::page_keyboard::keep_keyboard;
use super::row_list::{ListPage, RowList};
use super::threads::Inputs;
use sage_domain::chat::display_chat_title;
use sage_gpui_chat::agent::{
    archived_place, confirm_delete_label, delete_archived_chat_confirmed, restore_archived_chat,
};
use sage_gpui_core::state::{SettingsSection, SurfacePage, WorkbenchState};
use sage_gpui_core::ui::{action_button, confirm_buttons};

const ROW_PX: f32 = 67.0;

pub(super) struct ArchivePage {
    state: Entity<WorkbenchState>,
    chats: Vec<ArchivedChat>,
    drawn_from: Option<(Inputs, u64)>,
    host: HostChoice,
    search: Entity<InputState>,
    deleting: Option<String>,
    list: RowList,
    _subscriptions: [Subscription; 2],
}

struct ArchivedChat {
    host_id: HostId,
    project_id: String,
    place: SharedString,
    delete_label: SharedString,
    id: String,
    title: SharedString,
    updated_at: Option<i64>,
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
                    this.rebuild(cx);
                }
            }),
        ];
        let mut page = Self {
            state,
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
        if !is_current {
            self.rebuild(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some((Inputs::capture(state), state.rail_revision));
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.chats.clear();
        let has_computers = !state.hosts.records.is_empty();
        let hosts = state.all_known_hosts().into_iter();
        let containers = hosts
            .filter(|host_id| self.host.shown.shows(*host_id))
            .flat_map(|host_id| {
                let each = state.chat_containers_on(host_id);
                each.map(move |container| (host_id, container))
            });
        for (host_id, project) in containers {
            let on_computer = if has_computers {
                format!(" · {}", state.host_display_name(&host_id))
            } else {
                String::new()
            };
            let name = if project.name.is_empty() {
                "No project"
            } else {
                &project.name
            };
            let in_project = name.to_lowercase().contains(&query);
            for chat in &project.rail_archived {
                let title = display_chat_title(&chat.title);
                if in_project || title.to_lowercase().contains(&query) {
                    self.chats.push(ArchivedChat {
                        host_id,
                        project_id: project.id.clone(),
                        place: format!("{}{on_computer}", archived_place(name, chat.other_chats))
                            .into(),
                        delete_label: confirm_delete_label(chat.other_chats).into(),
                        id: chat.id.clone(),
                        title: title.into(),
                        updated_at: chat.updated_at,
                    });
                }
            }
        }
        self.chats.sort_by_key(|chat| Reverse(chat.updated_at));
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
            self.rebuild(cx);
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
        self.rebuild(cx);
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
        let none = self.chats.is_empty().then(|| {
            let shows_all = self.host.shown == HostFilter::All;
            if shows_all && self.search.read(cx).value().trim().is_empty() {
                "No archived threads."
            } else {
                "No archived threads match."
            }
        });
        let menu = self.render_host_menu(window, cx);
        page_frame("archive", "Archived threads", None::<Icon>, palette)
            .on_key_down(cx.listener(Self::on_escape))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(keep_keyboard))
            .child(page_column(tools).flex_shrink_0())
            .children(none.map(|line| page_column(page_note(line, palette)).flex_shrink_0()))
            .child(self.render_list("surface-archive", "Archived threads", menu, cx))
    }
}
