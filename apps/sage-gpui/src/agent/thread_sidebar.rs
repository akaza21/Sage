//! The open thread's place in Agent: its heading, its main chat, and its side threads.

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ListedThread;
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::HarnessMark;
use sage_workbench_store::UiTheme;

use super::binding_brand;
use crate::loading::render_load_error_box;
use crate::popover::{BoundsCell, PopoverAnchor, bounds_tracker};
use crate::state::WorkbenchState;
use crate::theme::{DarkThemePreset, SagePalette};
use crate::ui::{Labeled as _, Status, quiet_button, unread_dot};

mod heading;

pub(super) struct ThreadSidebar {
    state: Entity<WorkbenchState>,
    shown: Shown,
    side_threads_folded: bool,
    menu: Option<PopoverAnchor>,
    menu_focus: FocusHandle,
    more_focus: FocusHandle,
    refocus: bool,
    bounds: BoundsCell,
    _subscription: Subscription,
}

#[derive(PartialEq)]
struct Shown {
    look: (UiTheme, DarkThemePreset),
    title: SharedString,
    status: Option<Status>,
    computer: SharedString,
    mark: Option<HarnessMark>,
    main_chat: ChatRow,
    thread: Option<ListedThread>,
    side_chats: Vec<ChatRow>,
    active_chat_id: Option<String>,
    workspace_error: Option<String>,
    error: Option<String>,
}

#[derive(Clone, PartialEq)]
struct ChatRow {
    project_id: Option<String>,
    chat_id: Option<String>,
    title: SharedString,
    unread: bool,
}

pub(crate) fn thread_mark(state: &WorkbenchState, thread: &ListedThread) -> Option<HarnessMark> {
    let binding = thread.binding_id.as_deref()?;
    let brand = binding_brand(binding, &state.harnesses);
    Some(HarnessMark::from_harness(brand, binding, Some(binding)))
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
        };
        let main_chat_id = row.map(|row| row.thread.thread_id.as_str()).or(active);
        Self {
            look: (state.theme, state.dark_preset),
            title: state.thread_title(active).into(),
            status: row.and_then(|row| state.listed_thread_status(row)),
            computer: state.local_device_name().to_owned().into(),
            mark: row.and_then(|row| thread_mark(state, &row.thread)),
            main_chat: chat(
                main_chat_id,
                "Main chat".into(),
                row.is_some_and(|row| row.main_chat.unread),
            ),
            thread: row.map(|row| row.thread.clone()),
            side_chats: row
                .iter()
                .flat_map(|row| &row.side_chats)
                .map(|side| {
                    let title = state.shown_chat_title(&side.chat_id);
                    chat(Some(&side.chat_id), title.into(), side.work.unread)
                })
                .collect(),
            active_chat_id: state.active_chat_id.clone(),
            workspace_error: state.bootstrap_error.clone(),
            error: state.thread_list().error().map(str::to_owned),
        }
    }
}

impl ThreadSidebar {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        Self {
            shown: Shown::new(state.read(cx)),
            side_threads_folded: false,
            menu: None,
            menu_focus: cx.focus_handle(),
            more_focus: cx.focus_handle().tab_stop(true),
            refocus: false,
            bounds: BoundsCell::default(),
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

    fn render_chat(
        &self,
        chat: &ChatRow,
        icon: AssetIcon,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = self.shown.active_chat_id == chat.chat_id;
        let selector = format!(
            "thread-chat-{}",
            chat.chat_id.as_deref().unwrap_or_default()
        );
        let ChatRow {
            project_id,
            chat_id,
            title,
            unread,
        } = chat.clone();
        let dot = unread_dot(chat_id.as_deref().unwrap_or_default(), unread, palette);
        focusable_row(SharedString::from(selector.clone()), palette)
            .debug_selector(move || selector)
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected {
                palette.text_primary
            } else {
                palette.text_secondary
            })
            .when(selected, |row| row.bg(palette.row_selected))
            .labeled(title.clone())
            .aria_selected(selected)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let (Some(project_id), Some(chat_id)) = (&project_id, &chat_id) {
                    this.state.update(cx, |state, cx| {
                        state.select_chat_in_project(project_id, chat_id.clone(), cx);
                    });
                }
            }))
            .child(Icon::new(icon).size(px(15.0)).flex_shrink_0())
            .child(div().min_w_0().truncate().child(title))
            .children(dot)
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
                .debug_selector(|| "new-side-thread".to_owned())
                .h(px(36.0))
                .mt(px(4.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .role(Role::Button)
                .aria_label("New side thread")
                .on_click(new_side_thread)
                .child(Icon::new(IconName::Plus).size(px(15.0)).flex_shrink_0())
                .child("New side thread");
            return self
                .shown
                .thread
                .is_some()
                .then(|| row.into_any_element())
                .into_iter()
                .collect();
        }
        let folded = self.side_threads_folded;
        let chevron = if folded {
            AssetIcon::ChevronRight
        } else {
            AssetIcon::ChevronDown
        };
        let caption = focusable_row("thread-side-threads", palette)
            .debug_selector(|| "thread-side-threads".to_owned())
            .flex_1()
            .min_w_0()
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(7.0))
            .rounded(px(6.0))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.text_muted)
            .role(Role::Button)
            .aria_label("Side threads")
            .aria_expanded(!folded)
            .on_click(cx.listener(|this, _, _, cx| {
                this.side_threads_folded = !this.side_threads_folded;
                cx.notify();
            }))
            .child(Icon::new(chevron).size(px(12.0)).flex_shrink_0())
            .child(div().flex_1().child("Side threads"))
            .child(self.shown.side_chats.len().to_string());
        let caption = h_flex().mt(px(14.0)).flex_shrink_0().child(caption).child(
            quiet_button(
                "new-side-thread",
                IconName::Plus,
                "New side thread",
                palette,
            )
            .debug_selector(|| "new-side-thread".to_owned())
            .tab_index(0)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|button| button.border_color(palette.accent))
            .on_click(new_side_thread),
        );
        let rows = self.shown.side_chats.iter().filter(|_| !folded);
        std::iter::once(caption.into_any_element())
            .chain(rows.map(|chat| self.render_chat(chat, AssetIcon::CornerDownRight, palette, cx)))
            .collect()
    }
}

fn focusable_row(id: impl Into<SharedString>, palette: &SagePalette) -> Stateful<gpui::Div> {
    let (hover, focus) = (palette.row_hover, palette.accent);
    h_flex()
        .id(id.into())
        .w_full()
        .flex_shrink_0()
        .items_center()
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .hover(move |row| row.bg(hover))
        .focus_visible(move |row| row.border_color(focus))
}

fn error_box(
    id: &'static str,
    message: String,
    state: &Entity<WorkbenchState>,
    retry: fn(&mut WorkbenchState, &mut Context<WorkbenchState>),
    palette: SagePalette,
) -> impl IntoElement + use<> {
    let state = state.clone();
    let retry = move |cx: &mut App| {
        state.update(cx, |state, cx| {
            retry(state, cx);
            cx.notify();
        });
    };
    let error = render_load_error_box(id, message, palette, Some(Box::new(retry)));
    div().mt(px(14.0)).px(px(13.0)).child(error)
}

impl Render for ThreadSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        if std::mem::take(&mut self.refocus) {
            cx.defer_in(window, |this, window, cx| {
                if this.menu.is_none() && this.menu_focus.contains_focused(window, cx) {
                    window.focus(&this.more_focus, cx);
                }
            });
        }
        let workspace_error = self.shown.workspace_error.as_ref().map(|error| {
            error_box(
                "workspace-error",
                format!("Couldn't load workspace: {error}"),
                &self.state,
                |state, _| state.reload_bootstrap(),
                palette,
            )
        });
        let thread_error = self.shown.error.as_ref().map(|error| {
            error_box(
                "thread-sidebar-error",
                format!("Couldn't load this thread's chats: {error}"),
                &self.state,
                WorkbenchState::ensure_thread_list,
                palette,
            )
        });
        let menu = self.render_menu(&palette, window, cx);
        let chat = self.render_chat(
            &self.shown.main_chat,
            AssetIcon::MessageSquare,
            &palette,
            cx,
        );
        let content = v_flex()
            .id("thread-sidebar")
            .size_full()
            .pl(px(8.0))
            .overflow_y_scroll()
            .child(self.render_heading(&palette, cx))
            .child(div().h(px(12.0)).flex_shrink_0())
            .child(chat)
            .children(self.render_side_threads(&palette, cx))
            .children(workspace_error)
            .children(thread_error);
        div()
            .relative()
            .size_full()
            .child(bounds_tracker(self.bounds.clone()))
            .child(content)
            .children(menu)
    }
}
