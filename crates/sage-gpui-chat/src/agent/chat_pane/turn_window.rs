use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, Global, InteractiveElement as _, IntoElement, Pixels,
    ScrollHandle, Styled as _, Task, Window, canvas, px,
};
use gpui_component::text::TextViewState;
use sage_acp_protocol::contract::EntityRevision;
use sage_acp_store::{ItemContent, TurnProjection};
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};
use sage_workbench_store::{TranscriptDisplayPrefs, UiDensity};

use super::ChatPane;
use super::earlier_turns_ui::{LOAD_EARLIER_ROW_PX, TURN_GAP_PX};
use super::find_registry::RenderedFindRegistry;
use super::finished_work::centered_turn_slot;
use super::selectable_md::{ActiveSelectionScope, SelectionScope};
use crate::markdown::JumpAnchorSlot;
use sage_gpui_core::theme::{
    active_conversation_width, active_ui_density, active_ui_font_size, active_ui_zoom_pct,
};

const SETTLE_TIME: Duration = Duration::from_millis(500);
const MIN_LEN_PARSED_LATER: usize = 3 * 1024;
/// Maximum retained offscreen parsed Markdown bytes per pane (`#1421`).
pub const MAX_OFFSCREEN_MARKDOWN_BYTES: usize = 8 * 1024 * 1024;
/// Maximum resting turns retaining offscreen `TextViewState` entities per pane (`#1421`).
pub const MAX_OFFSCREEN_MARKDOWN_TURNS: usize = 24;
const ESTIMATED_MARKDOWN_TREE_MULTIPLIER: usize = 4;

type TurnLayout = ([Pixels; 3], u8, u16, UiDensity, TranscriptDisplayPrefs);

#[derive(Default)]
struct ScopeMarkdownStats {
    bytes: usize,
    views: usize,
}

#[derive(Default)]
struct OffscreenMarkdownRegistry {
    scopes: HashMap<SelectionScope, ScopeMarkdownStats>,
}

impl Global for OffscreenMarkdownRegistry {}

pub fn markdown_offscreen_bytes(cx: &App) -> usize {
    cx.try_global::<OffscreenMarkdownRegistry>()
        .map_or(0, |reg| reg.scopes.values().map(|s| s.bytes).sum())
}

pub fn markdown_offscreen_memory_stat(cx: &App) -> OwnerMemoryStat {
    let (bytes, views) = cx
        .try_global::<OffscreenMarkdownRegistry>()
        .map_or((0, 0), |reg| {
            reg.scopes.values().fold((0usize, 0usize), |(b, v), s| {
                (b.saturating_add(s.bytes), v.saturating_add(s.views))
            })
        });
    OwnerMemoryStat {
        owner_key: "agent.markdown_offscreen".to_owned(),
        class: OwnerRetentionClass::IntentionalWarmCache,
        live_bytes: bytes as u64,
        live_count: views,
        cap_bytes: Some(MAX_OFFSCREEN_MARKDOWN_BYTES as u64),
        cap_count: Some(MAX_OFFSCREEN_MARKDOWN_TURNS),
        active_jobs: 0,
        active_subscriptions: 0,
    }
}

struct KnownTurn {
    row: usize,
    revision: EntityRevision,
    drawn_since: Option<Instant>,
    last_active_seq: u64,
    text_bytes: usize,
    texts: Vec<(usize, Entity<TextViewState>)>,
}

#[derive(Default)]
pub(super) struct TurnWindow {
    turns: HashMap<String, KnownTurn>,
    layout: Option<TurnLayout>,
    pub(super) first_row: usize,
    pub(super) touched: HashSet<String>,
    pub(super) jump_anchor: Option<(String, JumpAnchorSlot)>,
    settling: Option<Task<()>>,
    seq: u64,
}

pub(super) struct TurnFrame {
    known: HashMap<String, KnownTurn>,
    next: HashMap<String, KnownTurn>,
    scope: SelectionScope,
    scroll: ScrollHandle,
    first_row: usize,
    draws_all: bool,
    is_settling: bool,
    seq: u64,
}

impl TurnWindow {
    pub(super) fn row_of(&self, turn_id: &str) -> Option<usize> {
        Some(self.turns.get(turn_id)?.row)
    }

    pub(super) fn release_scope(&mut self, scope: SelectionScope, cx: &mut App) {
        self.turns.clear();
        self.touched.clear();
        self.jump_anchor = None;
        self.settling = None;
        if cx.has_global::<OffscreenMarkdownRegistry>() {
            cx.global_mut::<OffscreenMarkdownRegistry>()
                .scopes
                .remove(&scope);
        }
    }

    pub(super) fn begin(
        &mut self,
        scope: SelectionScope,
        scroll: &ScrollHandle,
        display: TranscriptDisplayPrefs,
        jumped_to_turn: bool,
        window: &Window,
        cx: &App,
    ) -> TurnFrame {
        self.seq = self.seq.saturating_add(1);
        let (window_width, pane_width) = (window.viewport_size().width, scroll.bounds().size.width);
        let widths = [window_width, pane_width, active_conversation_width()];
        let (font_size, zoom_pct, density) = (
            active_ui_font_size(),
            active_ui_zoom_pct(),
            active_ui_density(),
        );
        let layout = Some((widths, font_size, zoom_pct, density, display));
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
            seq: self.seq,
        }
    }

    pub(super) fn finish(&mut self, frame: TurnFrame, cx: &mut Context<ChatPane>) {
        self.turns = frame.next;
        self.enforce_offscreen_markdown_budget(frame.scope, cx);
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
                pane.transcript_local_rev = pane.transcript_local_rev.wrapping_add(1);
                cx.notify();
            });
        }));
    }

    fn enforce_offscreen_markdown_budget(&mut self, scope: SelectionScope, cx: &mut App) {
        let mut resting_ids: Vec<(String, u64, usize)> = self
            .turns
            .iter()
            .filter(|(_, t)| t.drawn_since.is_none() && !t.texts.is_empty())
            .map(|(id, t)| (id.clone(), t.last_active_seq, t.text_bytes))
            .collect();
        resting_ids.sort_by_key(|(_, seq, _)| *seq);
        let mut total_bytes: usize = resting_ids.iter().map(|(_, _, b)| *b).sum();
        let mut retained_turns = resting_ids.len();
        for (id, _, bytes) in resting_ids {
            if total_bytes <= MAX_OFFSCREEN_MARKDOWN_BYTES
                && retained_turns <= MAX_OFFSCREEN_MARKDOWN_TURNS
            {
                break;
            }
            if let Some(turn) = self.turns.get_mut(&id) {
                turn.texts.clear();
                turn.text_bytes = 0;
                total_bytes = total_bytes.saturating_sub(bytes);
                retained_turns = retained_turns.saturating_sub(1);
            }
        }
        let (bytes, views) = self
            .turns
            .values()
            .filter(|t| t.drawn_since.is_none() && !t.texts.is_empty())
            .fold((0usize, 0usize), |(b, v), t| {
                (
                    b.saturating_add(t.text_bytes),
                    v.saturating_add(t.texts.len()),
                )
            });
        let reg = cx.default_global::<OffscreenMarkdownRegistry>();
        if bytes == 0 && views == 0 {
            reg.scopes.remove(&scope);
        } else {
            reg.scopes
                .insert(scope, ScopeMarkdownStats { bytes, views });
        }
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
                last_active_seq: self.seq,
                text_bytes: 0,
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
                known.text_bytes = 0;
            }
            known.last_active_seq = self.seq;
            known.drawn_since.get_or_insert(now);
        } else if has_settled {
            known.drawn_since = None;
            let mut bytes = 0usize;
            let mut views = Vec::new();
            for item in turn.items.as_slice() {
                let ItemContent::Text { text, .. } = &item.content else {
                    continue;
                };
                if text.as_str().len() <= MIN_LEN_PARSED_LATER {
                    continue;
                }
                let item_views =
                    RenderedFindRegistry::views_for_item(self.scope, item.id.as_str(), cx);
                if !item_views.is_empty() {
                    bytes = bytes.saturating_add(
                        text.as_str()
                            .len()
                            .saturating_mul(ESTIMATED_MARKDOWN_TREE_MULTIPLIER),
                    );
                    views.extend(item_views);
                }
            }
            known.text_bytes = bytes;
            known.texts = views;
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
