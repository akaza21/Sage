use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Point, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::NowPage;
use super::inbox_card::InboxCard;
use super::model::{InboxItem, InboxOrder, NowModel};
use crate::loading::{SpinnerSize, render_spinner};
use crate::state::SurfacePage;
use crate::theme::{SagePalette, ui_px};
use crate::ui::{tinted_icon, words};

const CARD_LEAVES: Duration = Duration::from_millis(150);
const EDGES_STEP: Duration = Duration::from_millis(280);
const TITLES_SLIDE: Duration = Duration::from_millis(260);
const UP_NEXT: usize = 3;

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn text_button(id: &'static str, label: &'static str, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.text_primary;
    words(12.0, palette.text_secondary, label)
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .px(px(10.0))
        .cursor_pointer()
        .font_medium()
        .hover(move |s| s.text_color(hover))
        .focus_visible(move |s| s.text_color(hover))
}

impl NowPage {
    pub(super) fn front_card(&self) -> Option<&Entity<InboxCard>> {
        self.cards.get(self.order.first()?)
    }

    pub(super) fn sync_deck(
        &mut self,
        before: &NowModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let front = self.front_card().cloned();
        let front_key = self.order.first().cloned();
        if !self.order_settled {
            self.order.clear();
        }
        let keeps_front = front
            .as_ref()
            .is_some_and(|card| self.picked == front_key || card.read(cx).is_in_use(window, cx));
        let place = |model: &NowModel, key: &str| {
            let item = model.inbox.iter().find(|item| item.key() == key);
            item.map(InboxItem::order)
        };
        self.order.retain(|key| {
            let now = place(&self.model, key);
            let stays = keeps_front && front_key.as_ref() == Some(key);
            now.is_some() && (stays || now == place(before, key))
        });
        let rank = |key: &str| self.model.inbox.iter().position(|item| item.key() == key);
        for (index, item) in self.model.inbox.iter().enumerate() {
            if self.order.iter().any(|key| key == item.key()) {
                continue;
            }
            let after = |key: &String| rank(key) > Some(index);
            let at = self.order.iter().position(after);
            let first = usize::from(
                self.order_settled
                    && self.order.first() == front_key.as_ref()
                    && (keeps_front || item.order() != InboxOrder::Request),
            );
            let end = self.order.len();
            let at = at.unwrap_or(end).max(first).min(end);
            self.order.insert(at, item.key().to_owned());
        }
        let ended = front_key.is_some_and(|key| {
            let moved_back = self.order_settled && self.order.first() != Some(&key);
            moved_back || !self.order.contains(&key)
        });
        self.order_settled |= self.model.ready;
        self.deck_backwards = false;
        self.sync_front(front.clone(), window, cx);
        if let Some(front) = front.filter(|_| ended) {
            let card = front.read(cx);
            let (left_by_itself, had_focus) = (!card.is_handled(), card.has_focus(window, cx));
            if left_by_itself {
                self.set_numbers(false, cx);
            }
            if had_focus {
                window.focus(&self.focus, cx);
            }
        }
        self.drop_ended_cards(cx);
    }

    fn drop_ended_cards(&mut self, cx: &mut Context<Self>) {
        let held = self.state.read(cx).open_requests.held();
        let held: Vec<_> = held.iter().map(|held| held.request_id()).collect();
        let ended = |key: &String, _: &mut Entity<InboxCard>| {
            !self.order.contains(key) && !held.contains(&key.as_str())
        };
        let ended: Vec<_> = self.cards.extract_if(ended).collect();
        for (_, card) in ended {
            if let Some((chat, text)) = card.read(cx).unsent_reply(cx) {
                self.state
                    .update(cx, |s, cx| s.keep_unsent_text(chat, text, cx));
            }
        }
    }

    fn sync_front(
        &mut self,
        before: Option<Entity<InboxCard>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self
            .order
            .first()
            .and_then(|key| self.model.inbox.iter().find(|item| item.key() == key));
        let front = item.map(|item| {
            self.cards
                .entry(item.key().to_owned())
                .or_insert_with(|| {
                    let (state, item) = (self.state.clone(), item.clone());
                    let page_scroll = self.scroll.clone();
                    cx.new(|cx| InboxCard::new(state, item, page_scroll, window, cx))
                })
                .clone()
        });
        if let (Some(front), Some(item)) = (&front, item) {
            front.update(cx, |card, cx| card.update_item(item, window, cx));
        }
        if before == front {
            return;
        }
        if let Some(front) = &front {
            let shows_numbers = self.shows_numbers();
            front.update(cx, |card, cx| card.came_to_front(shows_numbers, cx));
        }
        if before
            .as_ref()
            .is_some_and(|card| card.read(cx).is_opened())
        {
            self.scroll.set_offset(Point::default());
        }
        self.deck_turns = self.deck_turns.wrapping_add(1);
        self.leaving = before.map(|card| {
            let gone = cx.spawn(async move |page, cx| {
                cx.background_executor().timer(CARD_LEAVES).await;
                let _ = page.update(cx, |page, cx| {
                    page.leaving = None;
                    cx.notify();
                });
            });
            (card, gone)
        });
        cx.notify();
    }

    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.front_card().cloned();
        if self.order.len() > 1 {
            self.order.rotate_left(1);
            self.deck_backwards = true;
            self.sync_front(front, window, cx);
        }
    }

    fn can_undo(&self, cx: &Context<Self>) -> bool {
        !self.state.read(cx).open_requests.held().is_empty()
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let undone = self.state.update(cx, |s, cx| {
            let last = s.open_requests.held().last()?.request_id().to_owned();
            s.undo_answer(&last, cx)
        });
        let Some(undone) = undone else {
            return;
        };
        let answered_here = self.cards.contains_key(undone.request_id());
        self.sync(window, cx);
        self.bring_to_front(undone.request_id(), window, cx);
        self.deck_backwards = true;
        if !answered_here
            && let (Some(card), Some(text)) = (self.front_card().cloned(), undone.typed_text())
        {
            card.update(cx, |card, cx| card.restore_reply(text, window, cx));
        }
    }

    pub(super) fn bring_to_front(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let front = self.front_card().cloned();
        if let Some(at) = self.order.iter().position(|item| item == key) {
            let key = self.order.remove(at);
            self.picked = Some(key.clone());
            self.order.insert(0, key);
            self.deck_backwards = false;
            self.sync_front(front, window, cx);
        }
    }

    pub(super) fn render_inbox(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let count = self.order.len();
        v_flex()
            .child(self.section_head(
                "Inbox",
                "now-inbox-all",
                self.model.in_inbox.filter(|count| *count > 0),
                SurfacePage::Threads,
                palette,
                cx,
            ))
            .child(div().mt(px(12.0)).child(match self.front_card() {
                Some(card) => self.render_deck(card, palette),
                None => self.render_nothing_waiting(palette),
            }))
            .when(count > 1 || self.can_undo(cx), |inbox| {
                inbox.child(self.render_up_next(palette, cx))
            })
    }

    fn render_nothing_waiting(&self, palette: &SagePalette) -> Div {
        let line = if self.model.ready {
            "Nothing needs you right now."
        } else {
            "Checking your threads…"
        };
        h_flex()
            .debug_selector(|| "now-inbox-empty".to_owned())
            .h(px(120.0))
            .justify_center()
            .items_center()
            .gap(px(9.0))
            .rounded(px(14.0))
            .bg(palette.surface_elevated)
            .border_1()
            .border_color(palette.hairline)
            .text_size(ui_px(13.5))
            .text_color(palette.text_muted)
            .child(if self.model.ready {
                tinted_icon(AssetIcon::CircleCheck, 15.0, palette.success).into_any_element()
            } else {
                let color = palette.text_muted;
                render_spinner("now-inbox-loading", SpinnerSize::Sm, color, true)
            })
            .child(line)
    }

    fn render_deck(&self, card: &Entity<InboxCard>, palette: &SagePalette) -> Div {
        let turn = self.deck_turns;
        let behind = (self.order.len() - 1).min(2);
        let edges = (1..=behind).rev().map(|depth| {
            let step = depth as f32;
            div()
                .absolute()
                .left(px(14.0 * step))
                .right(px(14.0 * step))
                .h(px(40.0))
                .rounded(px(14.0))
                .bg(palette.submenu)
                .border_1()
                .border_color(palette.hairline)
                .opacity(if depth == 1 { 1.0 } else { 0.6 })
                .with_animation(
                    SharedString::from(format!("now-edge-{depth}-{turn}")),
                    Animation::new(EDGES_STEP).with_easing(ease_out),
                    move |edge, t| edge.bottom(px(-7.0 * (step + 1.0 - t))),
                )
        });
        let leaves_by = if self.deck_backwards { 22.0 } else { -22.0 };
        div()
            .relative()
            .children(edges)
            .child(div().relative().child(card.clone()))
            .children(self.leaving.as_ref().map(|(card, _)| {
                div()
                    .id(SharedString::from(format!("now-leaving-{turn}")))
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .child(card.clone())
                    .child(div().absolute().inset_0().occlude())
                    .with_animation(
                        SharedString::from(format!("now-leaves-{turn}")),
                        Animation::new(CARD_LEAVES),
                        move |card, t| card.top(px(leaves_by * t)).opacity(1.0 - t),
                    )
            }))
    }

    fn render_up_next(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let row_hover = palette.row_hover;
        let from = if self.deck_backwards { -32.0 } else { 32.0 };
        let next = self.order.iter().skip(1).take(UP_NEXT);
        let items = next.filter_map(|key| self.model.inbox.iter().find(|item| item.key() == key));
        v_flex()
            .child(
                h_flex()
                    .h(px(22.0))
                    .mt(px(22.0))
                    .mb(px(6.0))
                    .px(px(4.0))
                    .justify_between()
                    .items_center()
                    .text_size(ui_px(12.5))
                    .text_color(palette.text_muted)
                    .child(
                        div()
                            .flex_1()
                            .when(self.order.len() > 1, |label| label.child("Up next")),
                    )
                    .when(self.can_undo(cx), |row| {
                        row.child(
                            text_button("now-undo", "Undo", palette)
                                .text_color(palette.accent_text)
                                .on_click(cx.listener(|page, _, window, cx| page.undo(window, cx))),
                        )
                    })
                    .when(self.order.len() > 1, |row| {
                        row.child(
                            text_button("now-skip", "Skip for now", palette)
                                .on_click(cx.listener(|page, _, window, cx| page.skip(window, cx))),
                        )
                    }),
            )
            .child(
                v_flex()
                    .relative()
                    .children(items.enumerate().map(|(index, item)| {
                        let key = item.key().to_owned();
                        let headline = item.next_line();
                        h_flex()
                            .id(SharedString::from(format!("now-next-{key}")))
                            .debug_selector(move || format!("now-next-{}", index + 1))
                            .role(Role::Button)
                            .aria_label(headline.clone())
                            .tab_index(0)
                            .h(px(32.0))
                            .px(px(4.0))
                            .gap(px(10.0))
                            .items_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_size(ui_px(13.0))
                            .text_color(palette.text_secondary)
                            .hover(move |s| s.bg(row_hover))
                            .focus_visible(move |s| s.bg(row_hover))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.bring_to_front(&key, window, cx);
                            }))
                            .child(item.thread().status.icon(palette))
                            .child(div().min_w_0().truncate().child(headline))
                            .child(
                                div()
                                    .ml_auto()
                                    .min_w_0()
                                    .max_w(relative(0.5))
                                    .truncate()
                                    .text_color(palette.text_muted)
                                    .child(item.thread().title.clone()),
                            )
                    }))
                    .with_animation(
                        SharedString::from(format!("now-titles-{}", self.deck_turns)),
                        Animation::new(TITLES_SLIDE).with_easing(ease_out),
                        move |titles, t| titles.top(px(from * (1.0 - t))).opacity(t),
                    ),
            )
    }
}
