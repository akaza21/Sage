//! The open thread's place in Agent: its heading, which opens its own chat, and its side threads.

use gpui::{
    AnyElement, Context, Div, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ListedThread;
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;
use sage_workbench_store::UiTheme;

use super::{binding_mark, harness_of_binding};
use crate::loading::{
    DelayedLoadTracker, RetryCallback, render_delayed_loading_box, render_load_error_box,
};
use crate::popover::PopoverAnchor;
use crate::state::{SideChat, WorkbenchState};
use crate::theme::{DarkThemePreset, SagePalette, ui_px};
use crate::ui::{
    ComputerStatus, KeyboardStop as _, Named as _, Status, fold_icon, quiet_button, status_mark,
    unread_dot,
};

mod heading;
mod hover_overview;

pub(super) struct ThreadSidebar {
    state: Entity<WorkbenchState>,
    shown: Shown,
    side_threads_folded: bool,
    focus: FocusHandle,
    menu: Option<PopoverAnchor>,
    menu_chat_id: String,
    menu_focus: FocusHandle,
    more_focus: FocusHandle,
    refocus: bool,
    load_delay: DelayedLoadTracker,
    _subscription: Subscription,
}

#[derive(PartialEq)]
struct Shown {
    look: (UiTheme, DarkThemePreset),
    status: Option<Status>,
    words_without_status: &'static str,
    computer: SharedString,
    host_id: HostId,
    connection: ComputerStatus,
    mark: Option<HarnessMark>,
    main_chat: ChatRow,
    side_chats: Vec<ChatRow>,
    active_chat_id: Option<String>,
    workspace_error: Option<String>,
    error: Option<String>,
    loading: bool,
    hover_overview: bool,
}

#[derive(Clone, PartialEq)]
struct ChatRow {
    project_id: Option<String>,
    chat_id: Option<String>,
    title: SharedString,
    unread: bool,
    ongoing: Option<Status>,
    thread: Option<ListedThread>,
}

fn side_thread(state: &WorkbenchState, main_chat: &ListedThread, side: &SideChat) -> ListedThread {
    let mut chats = state
        .all_chat_containers()
        .flat_map(|project| &project.rail_chats);
    let chat = chats.find(|chat| chat.id == side.chat_id);
    ListedThread {
        thread_id: side.chat_id.clone(),
        title: chat.map_or(&side.title, |chat| &chat.title).clone(),
        binding_id: chat.and_then(|chat| chat.last_binding_id.clone()),
        ..main_chat.clone()
    }
}

pub(crate) fn thread_mark(state: &WorkbenchState, thread: &ListedThread) -> Option<HarnessMark> {
    let host_id = state.host_id_for_chat(&thread.thread_id);
    let binding = thread.binding_id.as_deref()?;
    Some(binding_mark(binding, state.harnesses_on(host_id)))
}

pub(crate) fn thread_agent(state: &WorkbenchState, thread: &ListedThread) -> Option<SharedString> {
    let host_id = state.host_id_for_chat(&thread.thread_id);
    let harnesses = state.harnesses_on(host_id);
    let harness = harness_of_binding(thread.binding_id.as_deref()?, harnesses)?;
    Some(harness.name.clone().into())
}

pub(crate) fn agent_name(state: &WorkbenchState, binding: &str) -> Option<SharedString> {
    let harness = harness_of_binding(binding, &state.harnesses)?;
    Some(harness.name.clone().into())
}

impl Shown {
    fn new(state: &WorkbenchState) -> Self {
        let active = state.active_chat_id.as_deref();
        let row = active.and_then(|chat_id| state.thread_of_chat(chat_id));
        let chat = |chat_id: Option<&str>, title: SharedString, unread| ChatRow {
            project_id: match row {
                Some(row) => Some(row.thread.project_id.clone()),
                None => chat_id.and_then(|chat_id| state.project_id_for_chat(chat_id)),
            },
            chat_id: chat_id.map(str::to_owned),
            title,
            unread,
            ongoing: None,
            thread: None,
        };
        let main_chat_id = row.map(|row| row.thread.thread_id.as_str()).or(active);
        let host_id = row.map_or_else(|| state.active_host_id(), |r| r.host_id);
        Self {
            look: (state.theme, state.dark_preset),
            status: row.and_then(|row| state.listed_thread_status(row)),
            words_without_status: row.map_or("Not started", |row| state.words_without_status(row)),
            computer: state.host_display_name(&host_id).into(),
            connection: ComputerStatus::of_host(state, &host_id, &state.palette()),
            host_id,
            mark: row.and_then(|row| thread_mark(state, &row.thread)),
            main_chat: ChatRow {
                thread: row.map(|row| row.thread.clone()),
                ..chat(
                    main_chat_id,
                    state.thread_title(active).into(),
                    row.is_some_and(|row| row.main_chat.unread),
                )
            },
            side_chats: row
                .iter()
                .flat_map(|row| row.side_chats.iter().map(|side| (&row.thread, side)))
                .map(|(main_chat, side)| {
                    let unsent = || state.unsent_side_text(side);
                    let unsent = (active != Some(&side.chat_id)).then(unsent).flatten();
                    let title = unsent.unwrap_or_else(|| state.shown_chat_title(&side.chat_id));
                    let status = state.side_chat_status(host_id, side);
                    ChatRow {
                        ongoing: status.filter(|status| status.is_ongoing()),
                        thread: Some(side_thread(state, main_chat, side)),
                        ..chat(Some(&side.chat_id), title.into(), side.work.unread)
                    }
                })
                .collect(),
            active_chat_id: state.active_chat_id.clone(),
            workspace_error: state.bootstrap_error.clone(),
            error: state.thread_list().error().map(str::to_owned),
            loading: !(state.bootstrap_loaded && state.thread_list().loaded()),
            hover_overview: state.sidebar_enrichment.show_hover_overview,
        }
    }
}

impl ThreadSidebar {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        Self {
            shown: Shown::new(state.read(cx)),
            side_threads_folded: false,
            focus: cx.focus_handle(),
            menu: None,
            menu_chat_id: String::new(),
            menu_focus: cx.focus_handle(),
            more_focus: cx.focus_handle().tab_stop(true),
            refocus: false,
            load_delay: DelayedLoadTracker::default(),
            _subscription: cx.observe(&state, |this, state, cx| {
                if state.read(cx).window_mode != WorkbenchWindowMode::Agent {
                    return;
                }
                state.update(cx, |state, cx| state.ensure_thread_list(cx));
                let shown = Shown::new(state.read(cx));
                if shown != this.shown {
                    this.shown = shown;
                    cx.notify();
                }
            }),
            state,
        }
    }

    pub(super) fn give_up_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.refocus = false;
        if self.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
    }

    fn chat_row(
        &self,
        chat: &ChatRow,
        selector: String,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.shown.active_chat_id == chat.chat_id;
        let (project_id, chat_id) = (chat.project_id.clone(), chat.chat_id.clone());
        let group = SharedString::from(format!("row-{selector}"));
        focusable_row(selector, palette)
            .group(group)
            .px(px(10.0))
            .rounded(px(8.0))
            .when(selected, |row| row.bg(palette.row_selected))
            .map(|row| self.describe_row(row, chat))
            .aria_selected(selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let (Some(project_id), Some(chat_id)) = (&project_id, &chat_id) {
                    this.state.update(cx, |state, cx| {
                        state.truncate_subagent_stack(0, cx);
                        state.select_chat_in_project(project_id, chat_id.clone(), cx);
                    });
                }
            }))
            .when_some(chat.thread.as_ref(), |row, thread| {
                Self::open_menu_on_right_click(row, thread.thread_id.clone(), cx)
            })
    }

    fn render_side_chat(
        &self,
        chat: &ChatRow,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let chat_id = chat.chat_id.as_deref().unwrap_or_default();
        let selector = format!("thread-chat-{chat_id}");
        let more = chat.thread.as_ref().map(|thread| {
            let id = format!("thread-more-{}", thread.thread_id).into();
            let group = format!("row-{selector}").into();
            self.render_more_button(id, &thread.thread_id, group, palette, cx)
        });
        let selected = self.shown.active_chat_id == chat.chat_id;
        let color = if selected {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        let row = self.chat_row(chat, selector, palette, cx);
        side_row(row, AssetIcon::CornerDownRight, color)
            .child(div().min_w_0().truncate().child(chat.title.clone()))
            .children(unread_dot(chat_id, chat.unread, palette))
            .child(div().flex_1())
            .children(chat.ongoing.map(|status| status_mark(status, palette)))
            .children(more)
            .into_any_element()
    }

    fn render_side_threads(&self, palette: &SagePalette, cx: &Context<Self>) -> Vec<AnyElement> {
        let new_side_thread = cx.listener(|this, _, _, cx| {
            this.side_threads_folded = false;
            this.state
                .update(cx, |state, cx| state.start_side_thread(cx));
        });
        if self.shown.side_chats.is_empty() {
            let row = focusable_row("new-side-thread", palette)
                .mt(px(4.0))
                .role(Role::Button)
                .aria_label("New side thread")
                .on_click(new_side_thread);
            let row = side_row(row, IconName::Plus, palette.text_muted).child("New side thread");
            let has_thread = self.shown.main_chat.thread.is_some();
            return Vec::from_iter(has_thread.then(|| row.into_any_element()));
        }
        let folded = self.side_threads_folded;
        let caption = focusable_row("thread-side-threads", palette)
            .flex_1()
            .min_w_0()
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(7.0))
            .rounded(px(6.0))
            .text_size(ui_px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.text_muted)
            .role(Role::Button)
            .aria_label("Side threads")
            .aria_expanded(!folded)
            .on_click(cx.listener(|this, _, _, cx| {
                this.side_threads_folded = !this.side_threads_folded;
                cx.notify();
            }))
            .child(fold_icon(!folded).size(px(12.0)).flex_shrink_0())
            .child(div().flex_1().child("Side threads"))
            .child(self.shown.side_chats.len().to_string());
        let caption = h_flex().mt(px(14.0)).flex_shrink_0().child(caption).child(
            quiet_button(
                "new-side-thread",
                IconName::Plus,
                "New side thread",
                palette,
            )
            .tab_index(0)
            .keyboard_outline(palette)
            .on_click(new_side_thread),
        );
        let rows = self.shown.side_chats.iter().filter(|_| !folded);
        std::iter::once(caption.into_any_element())
            .chain(rows.map(|chat| self.render_side_chat(chat, palette, cx)))
            .collect()
    }
}

fn side_row(row: Stateful<Div>, icon: impl Into<Icon>, color: Hsla) -> Stateful<Div> {
    row.h(px(36.0))
        .px(px(10.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .text_size(ui_px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon.into().size(px(15.0)).flex_shrink_0())
}

pub(crate) fn focusable_row(id: impl Into<SharedString>, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.row_hover;
    h_flex()
        .named(id)
        .w_full()
        .flex_shrink_0()
        .items_center()
        .cursor_pointer()
        .tab_index(0)
        .keyboard_outline(palette)
        .hover(move |row| row.bg(hover))
}

fn retry_with(
    state: &Entity<WorkbenchState>,
    retry: fn(&mut WorkbenchState, &mut Context<WorkbenchState>),
) -> Option<RetryCallback> {
    let state = state.clone();
    Some(Box::new(move |cx| {
        state.update(cx, |state, cx| {
            retry(state, cx);
            cx.notify();
        });
    }))
}

fn load_box(content: AnyElement) -> impl IntoElement {
    div().mt(px(14.0)).px(px(13.0)).child(content)
}

impl Render for ThreadSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        if std::mem::take(&mut self.refocus) && self.menu_focus.contains_focused(window, cx) {
            cx.defer_in(window, |this, window, cx| {
                if this.menu.is_none() {
                    window.focus(&this.more_focus, cx);
                }
            });
        }
        let reload = || retry_with(&self.state, WorkbenchState::retry_bootstrap_for_active_host);
        let workspace_error = self.shown.workspace_error.as_ref().map(|error| {
            load_box(render_load_error_box(
                "workspace-error",
                format!("Could not load workspace: {error}"),
                palette,
                reload(),
            ))
        });
        let thread_error = self.shown.error.as_ref().map(|error| {
            load_box(render_load_error_box(
                "thread-sidebar-error",
                format!("Could not load this thread's chats: {error}"),
                palette,
                retry_with(&self.state, WorkbenchState::ensure_thread_list),
            ))
        });
        let loading = self.shown.loading
            && self.shown.workspace_error.is_none()
            && self.shown.error.is_none();
        let id = "thread-sidebar-loading";
        let phase = (self.load_delay).sync(loading, Some(id), cx, |this| &mut this.load_delay);
        let loading =
            loading.then(|| load_box(render_delayed_loading_box(id, 3, phase, palette, reload())));
        let menu = self.render_menu(&palette, window, cx);
        let content = v_flex()
            .id("thread-sidebar")
            .size_full()
            .pl(px(8.0))
            .overflow_y_scroll()
            .child(self.render_heading(&palette, cx))
            .children(self.render_side_threads(&palette, cx))
            .children(loading)
            .children(workspace_error)
            .children(thread_error);
        div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .child(content)
            .children(menu)
    }
}
