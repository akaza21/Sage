use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, DragMoveEvent, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, list, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, h_virtual_list, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::ThreadsPage;
use super::super::filter::ThreadFilter;
use super::super::layout::Layout;
use super::{LaneKey, ProjectFilter};
use crate::surface::row_parts::selectable_list;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::host_icon_for;
use sage_gpui_core::ui::{ComputerStatus, Named as _, tinted_icon, words};

const MIN_LANE_PX: f32 = 270.0;
const HOST_GIVES_WAY: f32 = 1000.0;
const EDGE_PX: f32 = 48.0;
const EDGE_STEP_PX: f32 = 16.0;

pub(super) fn render_card_host_meta(
    host_id: sage_host_protocol::id::HostId,
    host_name: SharedString,
    offline_cached: bool,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .min_w(ui_px(if offline_cached { 82.0 } else { 30.0 }))
        .flex_shrink(HOST_GIVES_WAY)
        .gap(px(5.0))
        .items_center()
        .child(
            Icon::new(host_icon_for(&host_id))
                .size(px(13.0))
                .flex_shrink_0(),
        )
        .child(div().min_w_0().max_w(px(110.0)).truncate().child(host_name))
        .when(offline_cached, |p| {
            p.child(
                div()
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(palette.row_hover)
                    .text_size(ui_px(10.0))
                    .text_color(palette.text_muted)
                    .child("Cached"),
            )
        })
        .into_any_element()
}

#[derive(Clone)]
pub(super) struct DraggedCard {
    pub(super) thread_id: String,
    pub(super) title: SharedString,
    pub(super) to: LaneKey,
    pub(super) palette: SagePalette,
}

impl Render for DraggedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        div()
            .font_family(cx.theme().font_family.clone())
            .w(px(MIN_LANE_PX))
            .px(px(15.0))
            .py(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(palette.accent)
            .bg(palette.popover)
            .shadow_lg()
            .opacity(0.92)
            .text_size(ui_px(15.0))
            .line_height(ui_px(21.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.text_primary)
            .child(div().truncate().child(self.title.clone()))
    }
}

impl LaneKey {
    fn selector(&self) -> String {
        match self {
            Self::Status(filter) => format!("lane-{}", filter.as_str()),
            Self::NotStarted => "lane-Not started".to_owned(),
            Self::NotLoaded => "lane-Not loaded".to_owned(),
            Self::Project(ProjectFilter::Project(id)) => format!("lane-project-{id}"),
            Self::Project(_) => "lane-no-project".to_owned(),
            Self::Host(host_id) => format!("lane-host-{host_id}"),
        }
    }

    fn icon(&self, palette: &SagePalette) -> Icon {
        let (icon, color) = match self {
            Self::Status(ThreadFilter::Running) => (AssetIcon::LoaderCircle, palette.accent),
            Self::Status(ThreadFilter::Interrupted) => (AssetIcon::CirclePause, palette.text_muted),
            Self::Status(ThreadFilter::Done) => (AssetIcon::CircleCheck, palette.success),
            Self::Status(_) => (IconName::Inbox.into(), palette.warning),
            Self::NotStarted | Self::NotLoaded => (AssetIcon::Clock3, palette.text_muted),
            Self::Project(_) => (AssetIcon::Folder, palette.text_secondary),
            Self::Host(host_id) => (host_icon_for(host_id), palette.text_secondary),
        };
        tinted_icon(icon, 16.0, color).flex_shrink_0()
    }
}

impl ThreadsPage {
    pub(in super::super) fn render_board(
        &self,
        layout: Layout,
        width: f32,
        peek: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let palette = self.state.read(cx).palette();
        let count = self.board.lanes.len().max(1);
        let gap = if count > 3 { 16.0 } else { 21.0 };
        let gaps = gap * (count - 1) as f32;
        let lane = ((width - gaps) / count as f32).floor().max(MIN_LANE_PX);
        let sizes = Rc::new(vec![size(px(lane), px(0.0)); count]);
        selectable_list(
            &self.list.focus,
            "Threads",
            self.list.selected_index().is_none(),
            palette,
        )
        .debug_selector(|| "threads-board".to_owned())
        .relative()
        .mt(px(12.0))
        .mr(px((peek - layout.inset()).max(0.0)))
        .flex_1()
        .min_h_0()
        .on_drag_move(cx.listener(Self::scroll_board_at_edge))
        .child(
            h_virtual_list(
                cx.entity(),
                "threads-board",
                sizes,
                move |this, range, _, cx| {
                    let lanes = range.clone();
                    let lanes = lanes
                        .map(|index| this.render_lane(index, lane, layout, cx))
                        .collect();
                    this.follow_drawn_lanes(range, px(lane), cx);
                    lanes
                },
            )
            .gap(px(gap))
            .track_scroll(&self.board.scroll),
        )
        .child(Scrollbar::horizontal(&self.board.scroll))
    }

    fn follow_drawn_lanes(&self, range: Range<usize>, width: Pixels, cx: &mut Context<Self>) {
        if range == (0..1) && self.board.lanes.len() > 1 {
            return;
        }
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, cx| page.lanes_drawn(range, width, cx));
        });
    }

    fn lanes_drawn(&mut self, range: Range<usize>, width: Pixels, cx: &mut Context<Self>) {
        let lanes = self.board.lanes.iter_mut().enumerate();
        let mut resized = false;
        let top_cards = lanes
            .take(range.end)
            .skip(range.start)
            .map(|(index, lane)| {
                resized |= lane.fit_scrollbar_to_width(width);
                (index, lane.cards.logical_scroll_top().item_ix)
            })
            .collect();
        if resized {
            cx.notify();
        }
        if self.board.top_cards != top_cards {
            self.board.top_cards = top_cards;
            self.sync(cx);
        }
    }

    fn scroll_board_at_edge(
        &mut self,
        event: &DragMoveEvent<DraggedCard>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (at, bounds) = (event.event.position.x, event.bounds);
        let step = if at < bounds.left() + px(EDGE_PX) {
            EDGE_STEP_PX
        } else if at > bounds.right() - px(EDGE_PX) {
            -EDGE_STEP_PX
        } else {
            return;
        };
        let scroll = &self.board.scroll;
        let left = scroll.offset().x + px(step);
        let left = left.clamp(-scroll.max_offset().x, px(0.0));
        scroll.set_offset(point(left, px(0.0)));
        cx.notify();
    }

    fn render_lane(
        &self,
        index: usize,
        width: f32,
        layout: Layout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(lane) = self.board.lanes.get(index) else {
            return div().into_any_element();
        };
        let palette = self.state.read(cx).palette();
        let (key, dropped_on) = (lane.key.clone(), lane.key.clone());
        let offline = match &lane.key {
            LaneKey::Host(host_id) if lane.offline_cached => Some(ComputerStatus::of_host(
                self.state.read(cx),
                host_id,
                &palette,
            )),
            _ => None,
        };
        let title = format!("{}, {}", lane.title, lane.threads.len());
        v_flex()
            .named(lane.key.selector())
            .w(px(width))
            .h_full()
            .rounded(px(12.0))
            .drag_over::<DraggedCard>(move |style, card, _, _| {
                if card.to == key {
                    style.bg(palette.accent_surface)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |this, card: &DraggedCard, _, cx| {
                if card.to == dropped_on {
                    this.move_card(&card.thread_id, &card.to, cx);
                }
            }))
            .child(
                h_flex()
                    .id("heading")
                    .role(Role::Heading)
                    .aria_label(title)
                    .h(px(53.0))
                    .pt(px(8.0))
                    .flex_shrink_0()
                    .gap(px(9.0))
                    .items_center()
                    .text_size(ui_px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child(lane.key.icon(&palette))
                    .child(div().min_w_0().truncate().child(lane.title.clone()))
                    .child(
                        words(13.0, palette.text_muted, lane.threads.len().to_string())
                            .font_weight(FontWeight::NORMAL),
                    )
                    .when_some(offline, |hdr, status| {
                        hdr.child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(palette.row_hover)
                                .text_size(ui_px(10.5))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(palette.text_muted)
                                .child(format!("{} · cached", status.words)),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        list(
                            lane.cards.clone(),
                            cx.processor(move |this, card, window, cx| {
                                this.render_card(index, card, layout, window, cx)
                            }),
                        )
                        .size_full(),
                    )
                    .when(lane.threads.len() > 1, |cards| {
                        cards.child(Scrollbar::vertical(&lane.cards))
                    }),
            )
            .into_any_element()
    }
}
