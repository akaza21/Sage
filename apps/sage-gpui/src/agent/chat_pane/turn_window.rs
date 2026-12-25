use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollHandle, Styled as _, Subscription, Task, WeakEntity,
    Window, canvas, div, px,
};
use gpui_component::text::TextViewState;
use sage_acp_protocol::contract::EntityRevision;
use sage_acp_store::{ItemContent, TurnProjection};
use sage_workbench_store::{TranscriptDisplayPrefs, UiDensity};

use super::ChatPane;
use super::earlier_turns_ui::{LOAD_EARLIER_ROW_PX, TURN_GAP_PX};
use super::find_registry::RenderedFindRegistry;
use super::finished_work::centered_turn_slot;
use super::return_banner::{LoadedChatBodyProps, render_transcript};
use super::selectable_md::{ActiveSelectionScope, SelectionScope};
use crate::surface::AGES_CHANGE_AFTER;
use crate::theme::{active_conversation_width, active_ui_density, active_ui_font_size};

const SETTLE_TIME: Duration = Duration::from_millis(500);
const MIN_LEN_PARSED_LATER: usize = 3 * 1024;

type TurnLayout = ([Pixels; 3], u8, UiDensity, TranscriptDisplayPrefs);

struct KnownTurn {
    row: usize,
    revision: EntityRevision,
    drawn_since: Option<Instant>,
    texts: Vec<(usize, Entity<TextViewState>)>,
}

#[derive(Default)]
pub(super) struct TurnWindow {
    turns: HashMap<String, KnownTurn>,
    layout: Option<TurnLayout>,
    pub(super) first_row: usize,
    pub(super) touched: HashSet<String>,
    settling: Option<Task<()>>,
}

pub(super) struct TurnFrame {
    known: HashMap<String, KnownTurn>,
    next: HashMap<String, KnownTurn>,
    scope: SelectionScope,
    scroll: ScrollHandle,
    first_row: usize,
    draws_all: bool,
    is_settling: bool,
}

pub(super) struct Transcript {
    pane: WeakEntity<ChatPane>,
    pub(super) props: LoadedChatBodyProps,
    _pane_changes: Subscription,
    _ages: Task<()>,
}

impl Transcript {
    pub(super) fn new(pane: &Entity<ChatPane>, cx: &mut Context<Self>) -> Self {
        Self {
            pane: pane.downgrade(),
            props: LoadedChatBodyProps::default(),
            _pane_changes: cx.observe(pane, |_, _, cx| cx.notify()),
            _ages: cx.spawn(async move |transcript, cx| {
                loop {
                    cx.background_executor().timer(AGES_CHANGE_AFTER).await;
                    if transcript.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }),
        }
    }
}

impl Render for Transcript {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let props = &self.props;
        let drawn = self
            .pane
            .update(cx, |pane, cx| render_transcript(pane, props, window, cx));
        div().size_full().children(drawn.ok())
    }
}

impl TurnWindow {
    pub(super) fn begin(
        &mut self,
        scope: SelectionScope,
        scroll: &ScrollHandle,
        display: TranscriptDisplayPrefs,
        jumped_to_turn: bool,
        window: &Window,
        cx: &App,
    ) -> TurnFrame {
        let (window_width, pane_width) = (window.viewport_size().width, scroll.bounds().size.width);
        let widths = [window_width, pane_width, active_conversation_width()];
        let (font_size, density) = (active_ui_font_size(), active_ui_density());
        let layout = Some((widths, font_size, density, display));
        let has_new_layout = std::mem::replace(&mut self.layout, layout) != layout;
        let (selected_text, _) = ActiveSelectionScope::selected_text_in_scope(scope, cx);
        TurnFrame {
            known: std::mem::take(&mut self.turns),
            next: HashMap::new(),
            scope,
            scroll: scroll.clone(),
            first_row: self.first_row,
            draws_all: has_new_layout
                || jumped_to_turn
                || window.is_a11y_active()
                || !selected_text.is_empty(),
            is_settling: false,
        }
    }

    pub(super) fn finish(&mut self, frame: TurnFrame, cx: &mut Context<ChatPane>) {
        self.turns = frame.next;
        let turns = self.turns.values();
        let resting = turns.filter(|turn| turn.drawn_since.is_none());
        let texts = resting.flat_map(|turn| &turn.texts);
        let views = texts.map(|(_, view)| view.entity_id()).collect();
        RenderedFindRegistry::set_resting_views(frame.scope, views, cx);
        if !frame.is_settling || self.settling.is_some() {
            return;
        }
        self.settling = Some(cx.spawn(async move |pane, cx| {
            cx.background_executor().timer(SETTLE_TIME).await;
            let _ = pane.update(cx, |pane, cx| {
                pane.turn_window.settling = None;
                cx.notify();
            });
        }));
    }
}

impl ChatPane {
    pub(super) fn height_above_oldest_turn(&self, cx: &App) -> Option<Pixels> {
        let chat = (self.state.read(cx).chat_pages).get(self.last_chat_id.as_ref()?)?;
        let window = &self.turn_window;
        let oldest = (self.earlier_turns.chronological_turns(chat).iter())
            .find_map(|(_, turn, _)| window.turns.get(turn.id.as_str()))?;
        let top_of = |row| Some(self.scroll_handle.bounds_for_item(row)?.top());
        let height = top_of(oldest.row)? - top_of(window.first_row)?;
        let is_load_row_new = window.first_row == 0;
        let load_row = px(LOAD_EARLIER_ROW_PX + TURN_GAP_PX);
        Some(height - if is_load_row_new { load_row } else { px(0.0) })
    }
}

impl TurnFrame {
    pub(super) fn resting_height(
        &mut self,
        turn: &TurnProjection,
        is_always_drawn: bool,
        cx: &App,
    ) -> Option<Pixels> {
        let now = cx.background_executor().now();
        let row = self.first_row + self.next.len();
        let mut known = self
            .known
            .remove(turn.id.as_str())
            .filter(|known| known.revision == turn.revision)
            .unwrap_or_else(|| KnownTurn {
                row: usize::MAX,
                revision: turn.revision,
                drawn_since: Some(now),
                texts: Vec::new(),
            });
        let last_row = std::mem::replace(&mut known.row, row);
        let bounds = self.scroll.bounds_for_item(last_row);
        let has_settled = known
            .drawn_since
            .is_some_and(|since| now.duration_since(since) >= SETTLE_TIME);
        let is_far = bounds.is_some_and(|bounds| {
            let view = self.scroll.bounds();
            let top = bounds.top() + self.scroll.offset().y;
            top > view.bottom() + view.size.height
                || top + bounds.size.height < view.top() - view.size.height
        });
        if self.draws_all || is_always_drawn || !is_far {
            if has_settled {
                known.texts.clear();
            }
            known.drawn_since.get_or_insert(now);
        } else if has_settled {
            known.drawn_since = None;
            known.texts = turn
                .items
                .as_slice()
                .iter()
                .filter(|item| {
                    matches!(&item.content, ItemContent::Text { text, .. }
                        if text.as_str().len() > MIN_LEN_PARSED_LATER)
                })
                .flat_map(|item| {
                    RenderedFindRegistry::views_for_item(self.scope, item.id.as_str(), cx)
                })
                .collect();
        }
        let is_drawn = known.drawn_since.is_some();
        self.is_settling |= !is_always_drawn && is_drawn && !has_settled;
        self.next.insert(turn.id.as_str().to_owned(), known);
        (!is_drawn).then_some(bounds?.size.height)
    }
}

pub(super) fn render_turn_row(turn_id: String, turn: AnyElement, cx: &Context<ChatPane>) -> Div {
    let (clicked, typed) = (turn_id.clone(), turn_id.clone());
    centered_turn_slot(turn)
        .debug_selector(move || format!("turn-row-{turn_id}"))
        .capture_any_mouse_down(cx.listener(move |pane, _, _, _| {
            pane.turn_window.touched.insert(clicked.clone());
        }))
        .capture_key_down(cx.listener(move |pane, _, _, _| {
            pane.turn_window.touched.insert(typed.clone());
        }))
}

pub(super) fn render_resting_turn(height: Pixels) -> AnyElement {
    canvas(
        |bounds, window, _| {
            if window.content_mask().bounds.intersects(&bounds) {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .w_full()
    .h(height)
    .into_any_element()
}
