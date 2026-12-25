use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, IntoElement as _, Pixels, ScrollHandle, Styled as _, Task,
    Window, canvas,
};
use gpui_component::text::TextViewState;
use sage_acp_protocol::contract::EntityRevision;
use sage_acp_store::{ItemContent, TurnProjection};
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::find_registry::RenderedFindRegistry;
use super::selectable_md::{ActiveSelectionScope, SelectionScope};

const SETTLE_TIME: Duration = Duration::from_millis(500);
const MIN_LEN_PARSED_LATER: usize = 3 * 1024;

struct KnownTurn {
    row: usize,
    revision: EntityRevision,
    drawn_since: Option<Instant>,
    texts: Vec<(usize, Entity<TextViewState>)>,
}

#[derive(Default)]
pub(super) struct TurnWindow {
    turns: HashMap<String, KnownTurn>,
    layout: Option<(Pixels, Pixels, TranscriptDisplayPrefs)>,
    pub(super) first_row: usize,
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
        let pane_width = scroll.bounds().size.width;
        let layout = Some((window.viewport_size().width, pane_width, display));
        let has_new_layout = std::mem::replace(&mut self.layout, layout) != layout;
        TurnFrame {
            known: std::mem::take(&mut self.turns),
            next: HashMap::new(),
            scope,
            scroll: scroll.clone(),
            first_row: self.first_row,
            draws_all: has_new_layout
                || jumped_to_turn
                || window.is_a11y_active()
                || ActiveSelectionScope::has_text(scope, cx),
            is_settling: false,
        }
    }

    pub(super) fn finish(&mut self, frame: TurnFrame, cx: &Context<ChatPane>) {
        self.turns = frame.next;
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
        bounds
            .filter(|_| !is_drawn)
            .map(|bounds| bounds.size.height)
    }
}

pub(super) fn render_resting_turn(height: Pixels, pane: &Entity<ChatPane>) -> AnyElement {
    let pane = pane.downgrade();
    canvas(
        move |bounds, window, _| {
            if window.content_mask().bounds.intersects(&bounds) {
                window.on_next_frame(move |_, cx| {
                    let _ = pane.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .w_full()
    .h(height)
    .into_any_element()
}
