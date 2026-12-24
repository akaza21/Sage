mod answers;
mod arrivals;
mod arrived;
mod content;
mod held_enter;
mod opened;
mod quick_open;
mod search;
mod shape;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt as _, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    SpringAnimation, SpringConfig, SpringPlayback, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};
use sage_acp_store::OpenRequest;

use self::arrivals::Seen;
use self::quick_open::QuickOpen;
use self::search::Search;
pub(crate) use self::shape::NotchRoom;
use self::shape::{REST_HEIGHT, Shape};
use crate::editor::EditorView;
use crate::popover::BoundsCell;
use crate::requests::RequestCard;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{GROW_HEIGHT, GROW_WIDTH, SETTLE, SHRINK_WIDTH};

const FADE_OUT: Duration = Duration::from_millis(70);
const MAX_UP_NEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Rest,
    Arrived,
    Open,
    Search,
    QuickOpen,
    Answered,
}

struct Layer {
    seq: u64,
    mode: Mode,
    request: Option<(OpenRequest, RequestCard)>,
    text_scroll: ScrollHandle,
}

struct KeptReply {
    chat: String,
    text: String,
}

struct Sent {
    request_id: String,
    answer: String,
    title: String,
    at: Instant,
}

pub(crate) struct Notch {
    state: Entity<WorkbenchState>,
    seen: Seen,
    announced: HashSet<String>,
    arrived_meanwhile: Vec<String>,
    waiting: Vec<(OpenRequest, RequestCard)>,
    layer: Layer,
    leaving: Option<Layer>,
    leave_task: Option<Task<()>>,
    shown_at: Instant,
    selected: Option<usize>,
    picked: Option<usize>,
    pick_task: Option<Task<()>>,
    sent: Option<Sent>,
    hovered: bool,
    overdue: bool,
    shrink_task: Option<Task<()>>,
    search: Search,
    quick_open: Entity<QuickOpen>,
    reply: Entity<InputState>,
    reply_error: Option<String>,
    kept_replies: HashMap<String, KeptReply>,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    buttons: BoundsCell,
    drawn: Rc<Cell<Shape>>,
    target: Shape,
    room: Option<NotchRoom>,
    springs: (SpringConfig, SpringConfig),
    measured: Rc<Cell<(u64, f32)>>,
    enter_held_until: Option<Instant>,
    _subscriptions: [Subscription; 5],
}

impl Notch {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
        buttons: BoundsCell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = cx.new(|cx| InputState::new(window, cx));
        let search = Search::new(window, cx);
        let quick_open = cx.new(|cx| QuickOpen::new(state.clone(), editor, window, cx));
        let search_focus = search.input.focus_handle(cx);
        let subscriptions =
            [
                Self::watch_keys(cx),
                cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
                cx.subscribe_in(&reply, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.send_reply(window, cx),
                        InputEvent::Change if this.reply_error.take().is_some() => cx.notify(),
                        _ => {}
                    }
                }),
                cx.subscribe_in(
                    &search.input,
                    window,
                    |this, _, event: &InputEvent, _, cx| match event {
                        InputEvent::PressEnter { .. } => this.jump_to_picked(cx),
                        InputEvent::Change => this.find(cx),
                        _ => {}
                    },
                ),
                cx.on_focus_out(&search_focus, window, |this, _, window, cx| {
                    if this.state.read(cx).overlay == Some(ActiveOverlay::ChatSearch) {
                        this.search
                            .input
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                }),
            ];
        let mut notch = Self {
            seen: Seen::default(),
            state,
            announced: HashSet::new(),
            arrived_meanwhile: Vec::new(),
            waiting: Vec::new(),
            layer: Layer {
                seq: 0,
                mode: Mode::Rest,
                request: None,
                text_scroll: ScrollHandle::new(),
            },
            leaving: None,
            leave_task: None,
            shown_at: cx.background_executor().now(),
            selected: None,
            picked: None,
            pick_task: None,
            sent: None,
            hovered: false,
            overdue: false,
            shrink_task: None,
            search,
            quick_open,
            reply,
            reply_error: None,
            kept_replies: HashMap::new(),
            focus: cx.focus_handle(),
            return_focus: None,
            buttons,
            drawn: Rc::default(),
            target: Shape::default(),
            room: None,
            springs: (GROW_WIDTH, GROW_HEIGHT),
            measured: Rc::default(),
            enter_held_until: None,
            _subscriptions: subscriptions,
        };
        notch.sync(window, cx);
        notch
    }

    pub(super) fn count(&self) -> usize {
        if self.seen.on_now {
            0
        } else {
            self.waiting.len()
        }
    }

    fn aim(&mut self, room: NotchRoom) -> Shape {
        let (seq, content) = self.measured.get();
        let height = match self.layer.mode {
            _ if seq == self.layer.seq => content + 2.0,
            Mode::Answered => 50.0,
            _ => self.target.height.max(87.0),
        };
        let widest = if self.seen.is_editor { 600.0 } else { 632.0 };
        let target = match self.layer.mode {
            Mode::Rest => room.rest(self.count()),
            Mode::Arrived | Mode::Open | Mode::Search | Mode::QuickOpen => {
                room.grown(widest, height)
            }
            Mode::Answered => room.grown(430.0, height),
        };
        if target != self.target {
            let drawn = self.drawn.get();
            if target.width != self.target.width {
                self.springs.0 = if target.width > drawn.width {
                    GROW_WIDTH
                } else {
                    SHRINK_WIDTH
                };
            }
            if target.height != self.target.height {
                self.springs.1 = if target.height > drawn.height {
                    GROW_HEIGHT
                } else {
                    SETTLE
                };
            }
            self.target = target;
        }
        target
    }
}

pub(super) fn notch_room(buttons: &BoundsCell, window: &Window) -> NotchRoom {
    let viewport = f32::from(window.viewport_size().width);
    NotchRoom {
        viewport,
        buttons_left: buttons
            .get()
            .map_or(viewport, |bounds| f32::from(bounds.left())),
    }
}

impl Render for Notch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = notch_room(&self.buttons, window);
        let target = self.aim(room);
        let playback = if self.room.replace(room) == Some(room) {
            SpringPlayback::Running
        } else {
            SpringPlayback::Completed
        };
        let palette: SagePalette = self.state.read(cx).palette();
        let mode = self.layer.mode;
        let mut layers = Vec::with_capacity(2);
        if let Some(leaving) = &self.leaving {
            layers.push(self.render_leaving(leaving, room, target.width, &palette, window, cx));
        }
        layers.push(self.render_current(room, target.width, &palette, window, cx));

        let frame = div()
            .id("notch")
            .debug_selector(|| "notch".into())
            .absolute()
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.hovered = *hovered;
                this.shrink_unless_hovered(window, cx);
            }))
            .when(mode != Mode::Open, |frame| {
                frame.on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
            })
            .when(mode == Mode::Open, |frame| {
                frame
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                        this.dismiss(window, cx);
                    }))
            });
        let spring = |config, to: f32| {
            let spring = SpringAnimation::new(config).to(px(to));
            spring.with_epsilon(0.1).playback(playback)
        };
        let (width_drawn, height_drawn, center_drawn) =
            (self.drawn.clone(), self.drawn.clone(), self.drawn.clone());
        let frame = frame
            .with_spring(
                "notch-width",
                spring(self.springs.0, target.width),
                move |frame, width| {
                    let shape = Shape {
                        width: f32::from(width),
                        ..width_drawn.get()
                    };
                    width_drawn.set(shape);
                    shape::draw(frame, shape, &palette, layers)
                },
            )
            .with_spring(
                "notch-height",
                spring(self.springs.1, target.height),
                move |frame, height| {
                    height_drawn.set(Shape {
                        height: f32::from(height).max(REST_HEIGHT),
                        ..height_drawn.get()
                    });
                    frame
                },
            )
            .with_spring(
                "notch-center",
                spring(self.springs.0, target.center),
                move |frame, center| {
                    center_drawn.set(Shape {
                        center: f32::from(center),
                        ..center_drawn.get()
                    });
                    frame
                },
            );
        let is_searching = matches!(mode, Mode::Search | Mode::QuickOpen);
        let hidden = mode == Mode::Rest && self.seen.on_first_page;
        let behind = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.end_search(cx);
            }));
        div()
            .absolute()
            .inset_0()
            .when(is_searching, |notch| notch.child(behind))
            .when(!hidden, |notch| notch.child(frame))
    }
}
