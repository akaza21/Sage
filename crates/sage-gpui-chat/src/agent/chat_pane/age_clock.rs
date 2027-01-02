//! Isolated relative-age clock and leaf view for chat messages (`#1422`).
//!
//! Ticking the 60s age timer notifies ONLY subscribed `RelativeAgeHost` leaf views, never
//! `ChatPane`, `Transcript`, or `ComposerView`. Each leaf only re-renders when its own
//! formatted relative age string actually changes (so >24h turns perform 0 re-renders).

use gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, Render, RenderOnce, SharedString,
    Subscription, Task, Window,
};

use super::format::format_relative_clock;
use sage_gpui_core::ui::words;
use sage_gpui_core::workbench_shared::AGES_CHANGE_AFTER;

/// Isolated 60-second clock owned by `ChatPane` (`#1422`).
pub struct AgeClock {
    active: bool,
    task: Option<Task<()>>,
    ticks: u64,
}

impl AgeClock {
    pub fn new() -> Self {
        Self {
            active: false,
            task: None,
            ticks: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn tick_count(&self) -> u64 {
        self.ticks
    }

    pub fn tick_now(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        self.ticks = self.ticks.saturating_add(1);
        cx.notify();
    }

    pub fn sync(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active && (!active || self.task.is_some()) {
            return;
        }
        self.active = active;
        if !active {
            self.task = None;
            return;
        }
        if self.task.is_none() {
            self.task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AGES_CHANGE_AFTER).await;
                    let keep = this
                        .update(cx, |clock, cx| {
                            if !clock.active {
                                clock.task = None;
                                return false;
                            }
                            clock.ticks = clock.ticks.saturating_add(1);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    }
}

impl Default for AgeClock {
    fn default() -> Self {
        Self::new()
    }
}

struct RelativeAgeHost {
    at: i64,
    label: String,
    color: Hsla,
    _sub: Subscription,
}

impl RelativeAgeHost {
    fn new(clock: Entity<AgeClock>, at: i64, color: Hsla, cx: &mut Context<Self>) -> Self {
        let label = format_relative_clock(at);
        let sub = cx.observe(&clock, |this, _, cx| {
            let next = format_relative_clock(this.at);
            if next != this.label {
                this.label = next;
                cx.notify();
            }
        });
        Self {
            at,
            label,
            color,
            _sub: sub,
        }
    }
}

impl Render for RelativeAgeHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        words(11.0, self.color, self.label.clone())
    }
}

#[derive(IntoElement)]
struct RelativeAgeLeaf {
    key: SharedString,
    clock: Entity<AgeClock>,
    at: i64,
    color: Hsla,
}

impl RenderOnce for RelativeAgeLeaf {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            key,
            clock,
            at,
            color,
        } = self;
        let host = window.use_keyed_state(key, cx, |_, cx| {
            RelativeAgeHost::new(clock.clone(), at, color, cx)
        });
        host.update(cx, |h, _| {
            if h.at != at || h.color != color {
                h.at = at;
                h.color = color;
                h.label = format_relative_clock(at);
            }
        });
        host
    }
}

pub(super) fn render_relative_age(
    key: impl Into<SharedString>,
    at: i64,
    clock: &Entity<AgeClock>,
    color: Hsla,
) -> Option<AnyElement> {
    if at <= 0 {
        return None;
    }
    Some(
        RelativeAgeLeaf {
            key: key.into(),
            clock: clock.clone(),
            at,
            color,
        }
        .into_any_element(),
    )
}
