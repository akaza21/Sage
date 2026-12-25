//! Scroll pagination controls and async page loading for `ChatPane` (`S-61`, `S-104`).

use std::time::Instant;

use gpui::{
    AnyElement, AsyncApp, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Task,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::AcpChatPage;
use sage_ui_model::{ChatViewModel, project_chat_page};

use super::ChatPane;
use super::earlier_turns::{
    MAX_EARLIER_WINDOW_PAGES, PendingScrollRestore, SCROLL_BOTTOM_RELOAD_THRESHOLD_PX,
    SCROLL_TOP_LOAD_THRESHOLD_PX,
};
use crate::agent::widgets::conversation_column;
use crate::runtime::BackendRuntime;
use crate::theme::SagePalette;

pub(super) const LOAD_EARLIER_ROW_PX: f32 = 28.0;
pub(super) const TURN_GAP_PX: f32 = 20.0;

pub(super) struct LoadEarlierRowProps<'a> {
    pub slot_tag: &'a str,
    pub loading: bool,
    pub load_error: Option<&'a str>,
    pub project_id: String,
    pub chat_id: String,
    pub cursor: Option<PageCursor>,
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
        project_id,
        chat_id,
        cursor,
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
    let mark = if loading {
        PillMark::Loading
    } else if load_error.is_some() {
        PillMark::Icon(IconName::CircleAlert, palette.warning)
    } else {
        PillMark::Icon(IconName::ChevronUp, palette.text_muted)
    };
    let pill = history_pill(format!("load-earlier-{slot_tag}"), mark, label, palette);
    let cursor = cursor.filter(|_| !loading);
    conversation_column()
        .flex_shrink_0()
        .flex()
        .justify_center()
        .child(pill.when_some(cursor, |pill, cursor| {
            pill.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let (pid, cid) = (project_id.clone(), chat_id.clone());
                    click_pane.update(cx, |this, cx| {
                        this.load_earlier_turns(pid, cid, cursor.clone(), cx);
                    });
                })
        }))
        .into_any_element()
}

enum PillMark {
    Loading,
    Icon(IconName, Hsla),
}

fn history_pill(id: String, mark: PillMark, label: String, palette: &SagePalette) -> Stateful<Div> {
    let mark = match mark {
        PillMark::Loading => crate::loading::render_spinner(
            SharedString::from(format!("{id}-spinner")),
            crate::loading::SpinnerSize::Xs,
            palette.text_muted,
            true,
        ),
        PillMark::Icon(icon, color) => Icon::new(icon)
            .size(px(12.5))
            .text_color(color)
            .into_any_element(),
    };
    let selector = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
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
        .child(mark)
        .child(label)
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
    let retry = load_newer_error.filter(|_| !loading_newer).map(|error| {
        let mark = PillMark::Icon(IconName::CircleAlert, palette.warning);
        let label = format!("{error} · Retry");
        history_pill(format!("retry-newer-{slot_tag}"), mark, label, palette)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                retry_pane.update(cx, |this, cx| {
                    this.earlier_turns.clear_load_newer_error();
                    this.load_newer_turns(cx);
                });
            })
    });
    let (mark, label) = if loading_newer {
        (PillMark::Loading, "Loading newer turns…")
    } else {
        let down = PillMark::Icon(IconName::ChevronDown, palette.text_muted);
        (down, "Jump to latest messages")
    };
    let jump = history_pill(
        format!("jump-latest-{slot_tag}"),
        mark,
        label.into(),
        palette,
    )
    .map(|pill| {
        if loading_newer {
            return pill.text_color(palette.text_muted);
        }
        pill.cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                click_pane.update(cx, |this, cx| this.jump_to_latest_turns(cx));
            })
    });
    conversation_column()
        .flex()
        .flex_shrink_0()
        .gap(px(8.0))
        .justify_center()
        .items_center()
        .children(retry)
        .child(jump)
        .into_any_element()
}

/// Reads one page of a chat's history, or nothing if it cannot be read.
fn fetch_page(
    runtime: BackendRuntime,
    project_id: String,
    chat_id: String,
    cursor: PageCursor,
    cx: &AsyncApp,
) -> Task<Option<(AcpChatPage, ChatViewModel)>> {
    cx.background_executor().spawn(async move {
        let project = SageProjectId::parse(&project_id).ok()?;
        let chat = SageChatId::parse(&chat_id).ok()?;
        let page = runtime
            .acp()
            .load_chat_page(project, chat, Some(cursor))
            .ok()?;
        let view = project_chat_page(&page);
        Some((page, view))
    })
}

impl ChatPane {
    pub(super) fn maybe_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll_handle.max_offset().y).abs();
        if max_y <= 1.0 {
            return;
        }
        let cur_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        let now = Instant::now();
        if cur_y <= SCROLL_TOP_LOAD_THRESHOLD_PX
            && self.earlier_turns.can_auto_load_older(now)
            && !self.follow_bottom.is_following()
        {
            let target = {
                let s = self.state.read(cx);
                s.chat_pages.get(&cid).and_then(|loaded| {
                    let cursor = self.earlier_turns.effective_next_cursor(&loaded.page)?;
                    Some((
                        loaded.page.project_id.as_str().to_owned(),
                        loaded.page.chat_id.as_str().to_owned(),
                        cursor,
                    ))
                })
            };
            if let Some((pid, chat_id, cursor)) = target {
                self.load_earlier_turns(pid, chat_id, cursor, cx);
                return;
            }
        }
        if (max_y - cur_y) <= SCROLL_BOTTOM_RELOAD_THRESHOLD_PX
            && self.earlier_turns.has_newer_unloaded()
            && self.earlier_turns.can_auto_load_newer(now)
        {
            self.load_newer_turns(cx);
        }
    }

    pub(super) fn load_earlier_turns(
        &mut self,
        project_id: String,
        chat_id: String,
        cursor: PageCursor,
        cx: &mut Context<Self>,
    ) {
        if self.earlier_turns.loading {
            return;
        }
        self.earlier_turns.loading = true;
        self.earlier_turns.clear_load_older_error();
        let runtime = self.state.read(cx).runtime.clone();
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = fetch_page(runtime, project_id, chat_id, cursor, cx).await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading = false;
                if let Some((page, vm)) = fetched {
                    let prev_max_y = f32::from(pane.scroll_handle.max_offset().y).abs();
                    let prev_offset_y = f32::from(pane.scroll_handle.offset().y);
                    let had_turns = !page.turns.as_slice().is_empty();
                    pane.earlier_turns
                        .push_older_page(req_cursor, page, vm, false);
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
                } else {
                    pane.earlier_turns.record_load_older_error(
                        "Couldn't load earlier turns".to_owned(),
                        Instant::now(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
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
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        let Some((project_id, chat_id, runtime)) = ({
            let s = self.state.read(cx);
            s.chat_pages.get(&cid).map(|loaded| {
                (
                    loaded.page.project_id.as_str().to_owned(),
                    loaded.page.chat_id.as_str().to_owned(),
                    s.runtime.clone(),
                )
            })
        }) else {
            return;
        };
        self.earlier_turns.loading_newer = true;
        self.earlier_turns.clear_load_newer_error();
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = fetch_page(runtime, project_id, chat_id, cursor, cx).await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading_newer = false;
                if let Some((page, vm)) = fetched {
                    pane.earlier_turns
                        .push_reloaded_newer_page(req_cursor, page, vm, false);
                    if pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES {
                        pane.earlier_turns.pending_scroll_restore =
                            Some(PendingScrollRestore::AfterBottomAppendTrimTop {
                                keep_live_slot: false,
                            });
                    }
                } else {
                    pane.earlier_turns.unloaded_newer_cursors.push(req_cursor);
                    pane.earlier_turns.record_load_newer_error(
                        "Couldn't load newer turns".to_owned(),
                        Instant::now(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn jump_to_latest_turns(&mut self, cx: &mut Context<Self>) {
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
