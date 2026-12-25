//! Scroll pagination controls and async page loading for `ChatPane` (`S-61`, `S-104`).

use std::time::Instant;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::AcpChatPage;
use sage_ui_model::ChatViewModel;

use super::ChatPane;
use super::earlier_turns::{
    MAX_EARLIER_WINDOW_PAGES, PendingScrollRestore, SCROLL_BOTTOM_RELOAD_THRESHOLD_PX,
    SCROLL_TOP_LOAD_THRESHOLD_PX,
};
use super::message_marks::load_page;
use crate::agent::widgets::conversation_column;
use crate::theme::SagePalette;

pub(super) const LOAD_EARLIER_ROW_PX: f32 = 28.0;
pub(super) const TURN_GAP_PX: f32 = 20.0;

pub(super) struct LoadEarlierRowProps<'a> {
    pub slot_tag: &'a str,
    pub loading: bool,
    pub load_error: Option<&'a str>,
    pub can_load: bool,
}

pub(super) fn render_load_earlier_turns_row(
    props: LoadEarlierRowProps<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let LoadEarlierRowProps {
        slot_tag,
        loading,
        load_error,
        can_load,
    } = props;
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading {
        "Loading earlier turns…".to_owned()
    } else if let Some(err) = load_error {
        format!("{err} · Retry")
    } else {
        "Load earlier turns".to_owned()
    };
    let leading: AnyElement = if loading {
        crate::loading::render_spinner(
            SharedString::from(format!("earlier-turns-spin-{slot_tag}")),
            crate::loading::SpinnerSize::Xs,
            palette.text_muted,
            true,
        )
    } else if load_error.is_some() {
        Icon::new(IconName::CircleAlert)
            .size(px(12.5))
            .text_color(palette.warning)
            .into_any_element()
    } else {
        Icon::new(IconName::ChevronUp)
            .size(px(12.5))
            .text_color(palette.text_muted)
            .into_any_element()
    };
    conversation_column()
        .flex_shrink_0()
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id(SharedString::from(format!("load-earlier-{slot_tag}")))
                .h(px(LOAD_EARLIER_ROW_PX))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .when(!loading && can_load, |btn| {
                    btn.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            click_pane.update(cx, |this, cx| this.load_earlier_turns(cx));
                        })
                })
                .child(leading)
                .child(label),
        )
        .into_any_element()
}

pub(super) fn render_jump_to_latest_row(
    slot_tag: &str,
    loading_newer: bool,
    load_newer_error: Option<&str>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let click_pane = pane.clone();
    let retry_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading_newer {
        "Loading newer turns…"
    } else {
        "Jump to latest messages"
    };
    let mut row = conversation_column()
        .flex()
        .flex_shrink_0()
        .gap(px(8.0))
        .justify_center()
        .items_center();
    if let Some(err) = load_newer_error
        && !loading_newer
    {
        row = row.child(
            h_flex()
                .id(SharedString::from(format!("retry-newer-{slot_tag}")))
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    retry_pane.update(cx, |this, cx| {
                        this.earlier_turns.clear_load_newer_error();
                        this.load_newer_turns(cx);
                    });
                })
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(12.5))
                        .text_color(palette.warning),
                )
                .child(format!("{err} · Retry")),
        );
    }
    let jump_dbg = format!("jump-latest-{slot_tag}");
    let leading: gpui::AnyElement = if loading_newer {
        crate::loading::render_spinner(
            SharedString::from(format!("loading-newer-spinner-{slot_tag}")),
            crate::loading::SpinnerSize::Xs,
            palette.text_muted,
            true,
        )
    } else {
        Icon::new(IconName::ChevronDown)
            .size(px(12.5))
            .text_color(palette.text_muted)
            .into_any_element()
    };
    row.child(
        h_flex()
            .id(SharedString::from(jump_dbg.clone()))
            .debug_selector(move || jump_dbg.clone())
            .h(px(28.0))
            .px(px(12.0))
            .gap(px(6.0))
            .items_center()
            .rounded_full()
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline_strong)
            .text_size(px(12.0))
            .text_color(if loading_newer {
                palette.text_muted
            } else {
                palette.text_secondary
            })
            .when(!loading_newer, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, _, cx| {
                        click_pane.update(cx, |this, cx| this.jump_to_latest_turns(cx));
                    })
            })
            .child(leading)
            .child(label),
    )
    .into_any_element()
}

impl ChatPane {
    pub(super) fn maybe_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll_handle.max_offset().y).abs();
        if max_y <= 1.0 {
            return;
        }
        let cur_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let now = Instant::now();
        if cur_y <= SCROLL_TOP_LOAD_THRESHOLD_PX
            && self.earlier_turns.can_auto_load_older(now)
            && !self.follow_bottom.is_following()
            && self.load_earlier_turns(cx)
        {
            return;
        }
        if (max_y - cur_y) <= SCROLL_BOTTOM_RELOAD_THRESHOLD_PX
            && self.earlier_turns.has_newer_unloaded()
            && self.earlier_turns.can_auto_load_newer(now)
        {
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
        let page = &state.chat_pages.get(&chat_id)?.page;
        let (project, chat) = (page.project_id.clone(), page.chat_id.clone());
        let runtime = state.runtime.clone();
        let fetched =
            cx.background_spawn(async move { load_page(&runtime, project, chat, cursor) });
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
        if self.earlier_turns.loading {
            return true;
        }
        self.earlier_turns.loading = true;
        self.earlier_turns.clear_load_older_error();
        self.earlier_turns.older_load =
            self.fetch_page(cursor.clone(), cx, move |pane, fetched| {
                pane.earlier_turns.loading = false;
                let Some((page, vm)) = fetched else {
                    let error = "Couldn't load earlier turns".to_owned();
                    pane.earlier_turns
                        .record_load_older_error(error, Instant::now());
                    return;
                };
                let prev_max_y = f32::from(pane.scroll_handle.max_offset().y).abs();
                let prev_offset_y = f32::from(pane.scroll_handle.offset().y);
                let had_turns = !page.turns.as_slice().is_empty();
                pane.earlier_turns.push_older_page(cursor, page, vm, false);
                if had_turns {
                    pane.follow_bottom.pause();
                    let trim_bottom = pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES;
                    pane.earlier_turns.pending_scroll_restore =
                        Some(PendingScrollRestore::AfterTopPrepend {
                            prev_max_y,
                            prev_offset_y,
                            trim_bottom,
                        });
                }
            });
        true
    }

    pub(super) fn load_newer_turns(&mut self, cx: &mut Context<Self>) {
        if self.earlier_turns.loading_newer
            || !self.earlier_turns.has_newer_unloaded()
            || self.earlier_turns.newer_history_truncated
        {
            return;
        }
        let Some(cursor) = self.earlier_turns.unloaded_newer_cursors.pop() else {
            self.earlier_turns.reattach_live_newest(false);
            self.follow_bottom.pause();
            if self.earlier_turns.pages.len() >= MAX_EARLIER_WINDOW_PAGES {
                self.earlier_turns.pending_scroll_restore =
                    Some(PendingScrollRestore::AfterBottomAppendTrimTop {
                        keep_live_slot: true,
                    });
            }
            cx.notify();
            return;
        };
        self.earlier_turns.loading_newer = true;
        self.earlier_turns.clear_load_newer_error();
        self.earlier_turns.newer_load =
            self.fetch_page(cursor.clone(), cx, move |pane, fetched| {
                pane.earlier_turns.loading_newer = false;
                let Some((page, vm)) = fetched else {
                    pane.earlier_turns.unloaded_newer_cursors.push(cursor);
                    let error = "Couldn't load newer turns".to_owned();
                    pane.earlier_turns
                        .record_load_newer_error(error, Instant::now());
                    return;
                };
                pane.earlier_turns
                    .push_reloaded_newer_page(cursor, page, vm, false);
                if pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES {
                    pane.earlier_turns.pending_scroll_restore =
                        Some(PendingScrollRestore::AfterBottomAppendTrimTop {
                            keep_live_slot: false,
                        });
                }
            });
    }

    pub(super) fn jump_to_latest_turns(&mut self, cx: &mut Context<Self>) {
        self.drop_jump(cx);
        self.earlier_turns.clear();
        self.follow_bottom.reset();
        let scope = super::selectable_md::SelectionScope::ChatPane(
            super::selectable_md::ChatScopeSlot::from_tag(self.slot.tag()),
        );
        super::scroll_owner::TranscriptScrollOwner::apply_scroll_to_bottom(
            scope,
            &self.scroll_handle,
            super::scroll_owner::ScrollWriteKind::ExplicitJump,
            cx,
        );
        cx.notify();
    }
}
