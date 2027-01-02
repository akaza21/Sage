use std::time::Instant;

use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Task, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::AcpChatPage;
use sage_ui_model::ChatViewModel;

use super::ChatPane;
use super::earlier_turns::{PageLoad, WindowChange};
use super::message_marks::load_page;
use crate::agent::widgets::conversation_column;
use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) const LOAD_EARLIER_ROW_PX: f32 = 28.0;
pub(super) const TURN_GAP_PX: f32 = 20.0;
const LOAD_DISTANCE: Pixels = px(160.0);

enum PillMark {
    Loading,
    Failed,
    Icon(IconName),
}

struct HistoryPill {
    id: String,
    mark: PillMark,
    label: SharedString,
    on_click: Option<fn(&mut ChatPane, &mut Context<ChatPane>)>,
}

impl HistoryPill {
    fn render(self, pane: &Entity<ChatPane>, palette: &SagePalette) -> Stateful<Div> {
        let icon = |icon, color| Icon::new(icon).size(px(12.5)).text_color(color);
        let mark = match self.mark {
            PillMark::Loading => sage_gpui_core::loading::render_spinner(
                SharedString::from(format!("{}-spinner", self.id)),
                sage_gpui_core::loading::SpinnerSize::Xs,
                palette.text_muted,
                true,
            ),
            PillMark::Failed => icon(IconName::CircleAlert, palette.danger).into_any_element(),
            PillMark::Icon(name) => icon(name, palette.text_muted).into_any_element(),
        };
        let (selector, hover) = (self.id.clone(), palette.row_hover);
        h_flex()
            .id(SharedString::from(self.id))
            .debug_selector(move || selector)
            .h(px(LOAD_EARLIER_ROW_PX))
            .px(px(12.0))
            .gap(px(6.0))
            .rounded_full()
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline_strong)
            .text_size(ui_px(12.0))
            .text_color(palette.text_secondary)
            .child(mark)
            .child(self.label)
            .when_some(self.on_click, |pill, on_click| {
                let pane = pane.clone();
                pill.cursor_pointer()
                    .hover(move |pill| pill.bg(hover))
                    .on_click(move |_, _, cx| pane.update(cx, on_click))
            })
    }
}

fn history_row() -> Div {
    conversation_column()
        .flex()
        .flex_shrink_0()
        .gap(px(8.0))
        .justify_center()
        .items_center()
}

pub(super) fn render_load_earlier_turns_row(
    slot_tag: &str,
    load: &PageLoad,
    can_load: bool,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> Div {
    let (mark, label) = match load.error {
        _ if load.is_running => (PillMark::Loading, "Loading earlier turns…".into()),
        Some((error, _)) => (PillMark::Failed, format!("{error} · Retry").into()),
        None => (
            PillMark::Icon(IconName::ChevronUp),
            "Load earlier turns".into(),
        ),
    };
    let pill = HistoryPill {
        id: format!("load-earlier-{slot_tag}"),
        mark,
        label,
        on_click: (can_load && !load.is_running).then_some(|pane, cx| {
            pane.load_earlier_turns(cx);
        }),
    };
    history_row().child(pill.render(pane, palette))
}

pub(super) fn render_jump_to_latest_row(
    slot_tag: &str,
    load: &PageLoad,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> Div {
    let error = load.error.filter(|_| !load.is_running);
    let retry = error.map(|(error, _)| HistoryPill {
        id: format!("retry-newer-{slot_tag}"),
        mark: PillMark::Failed,
        label: format!("{error} · Retry").into(),
        on_click: Some(ChatPane::load_newer_turns),
    });
    let id = format!("jump-latest-{slot_tag}");
    let jump = if load.is_running {
        let pill = HistoryPill {
            id,
            mark: PillMark::Loading,
            label: "Loading newer turns…".into(),
            on_click: None,
        };
        pill.render(pane, palette).text_color(palette.text_muted)
    } else {
        let pill = HistoryPill {
            id,
            mark: PillMark::Icon(IconName::ChevronDown),
            label: "Jump to latest messages".into(),
            on_click: Some(ChatPane::jump_to_latest_turns),
        };
        pill.render(pane, palette)
    };
    history_row()
        .children(retry.map(|retry| retry.render(pane, palette)))
        .child(jump)
}

impl ChatPane {
    pub(super) fn maybe_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        let bottom = self.scroll_handle.max_offset().y;
        if bottom <= px(1.0) {
            return;
        }
        let (y, now) = (-self.scroll_handle.offset().y, Instant::now());
        if y <= LOAD_DISTANCE
            && self.earlier_turns.older.may_start(now)
            && !self.follow_bottom.is_following()
            && self.load_earlier_turns(cx)
        {
            return;
        }
        if bottom - y <= LOAD_DISTANCE && self.earlier_turns.newer.may_start(now) {
            self.load_newer_turns(cx);
        }
    }

    /// Loads one page in the background and hands it over if this chat is still shown.
    fn fetch_page(
        &self,
        cursor: PageCursor,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<(AcpChatPage, ChatViewModel)>) + 'static,
    ) -> Option<Task<()>> {
        let chat_id = self.last_chat_id.clone()?;
        let state = self.state.read(cx);
        let host_id = state.active_host_id();
        let page = &state.chat_pages.get(&chat_id)?.page;
        let (project, chat) = (page.project_id.clone(), page.chat_id.clone());
        let runtime = state.runtime.clone();
        let fetched =
            cx.background_spawn(async move { load_page(&runtime, host_id, project, chat, cursor) });
        cx.notify();
        Some(cx.spawn(async move |pane, cx| {
            let fetched = fetched.await;
            let _ = pane.update(cx, |pane, cx| {
                if pane.last_chat_id.as_ref() == Some(&chat_id) {
                    then(pane, fetched);
                    cx.notify();
                }
            });
        }))
    }

    /// Whether there are earlier turns to load.
    pub(super) fn load_earlier_turns(&mut self, cx: &mut Context<Self>) -> bool {
        let chat_id = self.last_chat_id.as_ref();
        let chat = chat_id.and_then(|id| self.state.read(cx).chat_pages.get(id));
        let cursor = chat.and_then(|chat| self.earlier_turns.effective_next_cursor(&chat.page));
        let Some(cursor) = cursor else {
            return false;
        };
        let older = &mut self.earlier_turns.older;
        if older.is_running {
            return true;
        }
        (older.is_running, older.error) = (true, None);
        self.earlier_turns.older.task =
            self.fetch_page(cursor.clone(), cx, move |pane, fetched| {
                pane.earlier_turns.older.is_running = false;
                let Some((page, view)) = fetched else {
                    let error = "Could not load earlier turns";
                    return pane.earlier_turns.older.fail(error, Instant::now());
                };
                if !page.turns.as_slice().is_empty() {
                    pane.follow_bottom.pause();
                    pane.earlier_turns.change = Some(WindowChange::AddedAbove {
                        max_y: pane.scroll_handle.max_offset().y,
                        offset_y: pane.scroll_handle.offset().y,
                    });
                }
                (pane.earlier_turns).push_older_page(cursor, page, view, false);
            });
        true
    }

    pub(super) fn load_newer_turns(&mut self, cx: &mut Context<Self>) {
        let turns = &mut self.earlier_turns;
        if turns.newer.is_running || !turns.has_newer_unloaded() || turns.newer_history_truncated {
            return;
        }
        let Some(cursor) = turns.unloaded_newer_cursors.pop() else {
            turns.reattach_live_newest();
            turns.change = Some(WindowChange::AddedBelow);
            self.follow_bottom.pause();
            return cx.notify();
        };
        (turns.newer.is_running, turns.newer.error) = (true, None);
        self.earlier_turns.newer.task =
            self.fetch_page(cursor.clone(), cx, move |pane, fetched| {
                let turns = &mut pane.earlier_turns;
                turns.newer.is_running = false;
                let Some((page, view)) = fetched else {
                    turns.unloaded_newer_cursors.push(cursor);
                    return (turns.newer).fail("Could not load newer turns", Instant::now());
                };
                turns.push_reloaded_newer_page(cursor, page, view);
                turns.change = Some(WindowChange::AddedBelow);
            });
    }
}
