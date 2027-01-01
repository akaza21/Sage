mod answers;
mod arrivals;
mod arrived;
mod content;
mod held_enter;
mod opened;
mod quick_open;
mod shape;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt as _, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, SpringAnimation, SpringConfig,
    SpringPlayback, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};
use sage_acp_store::OpenRequest;

use self::arrivals::Seen;
use self::quick_open::QuickOpen;
pub(crate) use self::shape::NotchRoom;
use self::shape::{REST_HEIGHT, Shape};
use crate::editor::EditorView;
use crate::platform::{TargetPlatform, titlebar_chrome};
use crate::popover::BoundsCell;
use crate::requests::{RequestCard, RequestTextBox};
use crate::shell::editor_menus::ALL_TITLES_VIEWPORT;
use crate::state::WorkbenchState;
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
    Answered,
}

struct Layer {
    seq: u64,
    mode: Mode,
    request: Option<(OpenRequest, RequestCard)>,
    text: RequestTextBox,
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
    quick_open: Entity<QuickOpen>,
    reply: Entity<InputState>,
    reply_error: Option<String>,
    kept_replies: HashMap<String, KeptReply>,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    buttons: (BoundsCell, BoundsCell),
    drawn: Rc<Cell<Shape>>,
    target: Shape,
    room: Option<NotchRoom>,
    springs: (SpringConfig, SpringConfig),
    measured: Rc<Cell<(u64, f32)>>,
    enter_held_until: Option<Instant>,
    _subscriptions: [Subscription; 3],
}

impl Notch {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
        buttons: (BoundsCell, BoundsCell),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = cx.new(|cx| InputState::new(window, cx));
        let quick_open = cx.new(|cx| QuickOpen::new(state.clone(), editor, window, cx));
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
                text: RequestTextBox::default(),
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
            Mode::Arrived | Mode::Open | Mode::Search => room.grown(widest, height),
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

pub(super) fn notch_room(
    snap: &WorkbenchState,
    buttons: &(BoundsCell, BoundsCell),
    window: &Window,
) -> NotchRoom {
    use sage_domain::chat::WorkbenchWindowMode;

    let viewport = f32::from(window.viewport_size().width);
    let left_inset = titlebar_chrome(TargetPlatform::CURRENT).left_inset_px;
    let wordmark_extra = 29.0 + f32::from(crate::theme::ui_px(13.0)) * 3.2;
    let fallback_left = left_inset
        + match snap.window_mode {
            WorkbenchWindowMode::Surface if snap.shows_first_page() => 300.0 + wordmark_extra,
            WorkbenchWindowMode::Surface => 300.0,
            WorkbenchWindowMode::Agent => 325.0,
            WorkbenchWindowMode::Editor if viewport >= ALL_TITLES_VIEWPORT => 610.0,
            WorkbenchWindowMode::Editor => 265.0,
        };
    let measured_left = buttons
        .0
        .get()
        .map_or(fallback_left, |bounds| f32::from(bounds.right()));
    let extra = match snap.window_mode {
        WorkbenchWindowMode::Surface if snap.shows_first_page() => wordmark_extra,
        WorkbenchWindowMode::Surface => 0.0,
        WorkbenchWindowMode::Agent => 130.0,
        WorkbenchWindowMode::Editor => 76.0,
    };
    NotchRoom {
        viewport,
        left_floor: measured_left + extra,
        buttons_left: buttons
            .1
            .get()
            .map_or(viewport, |bounds| f32::from(bounds.left())),
    }
}

impl Render for Notch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = notch_room(self.state.read(cx), &self.buttons, window);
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
            .when(matches!(mode, Mode::Arrived | Mode::Answered), |frame| {
                frame.capture_any_mouse_down(|_, window, _| window.prevent_default())
            })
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
        let is_searching = mode == Mode::Search;
        let hidden = mode == Mode::Rest && self.seen.on_first_page;
        let behind = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.state.update(cx, |state, cx| state.close_overlay(cx));
            }));
        div()
            .absolute()
            .inset_0()
            .when(is_searching, |notch| notch.child(behind))
            .when(!hidden, |notch| notch.child(frame))
    }
}
