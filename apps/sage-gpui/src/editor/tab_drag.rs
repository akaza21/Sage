use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Modifiers, Render, SharedString, Stateful,
    Subscription, Window, div, prelude::*, px, relative,
};

use crate::platform::TargetPlatform;
use crate::state::{EditorSideAt, EditorTab, EditorTabKind, TabLanding};
use crate::theme::SagePalette;

use super::EditorView;
use super::tab_strip::STRIP_HEIGHT;

const LANDING_FILL: f32 = 0.16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabDrag {
    from: EditorSideAt,
    tab_id: String,
}

struct DraggedTab {
    title: SharedString,
    palette: SagePalette,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(240.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(self.palette.hairline_strong)
            .bg(self.palette.popover)
            .text_size(px(13.0))
            .text_color(self.palette.text_primary)
            .truncate()
            .child(self.title.clone())
    }
}

const fn copies_tab(modifiers: Modifiers) -> bool {
    if TargetPlatform::CURRENT.is_macos() {
        modifiers.alt
    } else {
        modifiers.control
    }
}

impl EditorView {
    pub(super) fn cancel_tab_drag_on_escape(cx: &mut Context<Self>) -> Subscription {
        let view = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" || !cx.has_active_drag() {
                return;
            }
            let is_tab = view.update(cx, |view, cx| view.end_tab_drag(cx));
            if is_tab.is_ok_and(|is_tab| is_tab) {
                cx.stop_active_drag(window);
                cx.stop_propagation();
            }
        })
    }

    fn end_tab_drag(&mut self, cx: &mut Context<Self>) -> bool {
        self.tab_landing = None;
        cx.notify();
        std::mem::take(&mut self.is_tab_dragged)
    }

    pub(super) fn forget_ended_tab_drag(&mut self, cx: &App) {
        if !cx.has_active_drag() {
            self.is_tab_dragged = false;
            self.tab_landing = None;
        }
    }

    fn show_tab_landing(&mut self, landing: Option<TabLanding>, cx: &mut Context<Self>) {
        if self.tab_landing != landing {
            self.tab_landing = landing;
            cx.notify();
        }
    }

    pub(super) fn draggable_tab(
        &self,
        element: Stateful<Div>,
        at: EditorSideAt,
        index: usize,
        tab: &EditorTab,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let title = SharedString::from(tab.title.clone());
        let drag = TabDrag {
            from: at,
            tab_id: tab.id.clone(),
        };
        let view = cx.weak_entity();
        element
            .on_drag(drag, move |_, _, _, cx| {
                let _ = view.update(cx, |view, _| view.is_tab_dragged = true);
                let title = title.clone();
                cx.new(|_| DraggedTab { title, palette })
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<TabDrag>, _, cx| {
                    let pointer = event.event.position;
                    let shown = event
                        .bounds
                        .intersect(&this.tab_scroll[at as usize].bounds());
                    if this.tab_landing.is_some() && shown.contains(&pointer) {
                        let index = index + usize::from(pointer.x > event.bounds.center().x);
                        this.show_tab_landing(Some(TabLanding::Strip { at, index }), cx);
                    }
                }),
            )
            .children(
                [index, index + 1]
                    .into_iter()
                    .filter(|index| {
                        self.tab_landing == Some(TabLanding::Strip { at, index: *index })
                    })
                    .map(|landing| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .w(px(2.0))
                            .bg(palette.accent)
                            .map(|line| match landing == index {
                                true => line.left(px(-1.0)),
                                false => line.right(px(-1.0)),
                            })
                    }),
            )
    }

    pub(super) fn drag_tab_out_of_sides(
        &mut self,
        event: &DragMoveEvent<TabDrag>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            self.show_tab_landing(None, cx);
        }
    }

    pub(super) fn droppable_side(
        &self,
        element: Stateful<Div>,
        at: EditorSideAt,
        tab_count: usize,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        element
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<TabDrag>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        let landing = this.landing_in_side(event, at, tab_count, cx);
                        this.show_tab_landing(landing, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|this, drag: &TabDrag, window, cx| {
                let landing = this.tab_landing;
                this.end_tab_drag(cx);
                if let Some(landing) = landing {
                    let copy = copies_tab(window.modifiers());
                    this.state.update(cx, |st, cx| {
                        st.move_editor_tab(drag.from, &drag.tab_id, landing, copy, cx);
                    });
                }
            }))
            .children(self.render_landing_area(at, palette))
    }

    fn landing_in_side(
        &self,
        event: &DragMoveEvent<TabDrag>,
        at: EditorSideAt,
        tab_count: usize,
        cx: &App,
    ) -> Option<TabLanding> {
        let drag = event.drag(cx);
        let inside = event.event.position - event.bounds.origin;
        if inside.y < px(STRIP_HEIGHT) {
            return Some(TabLanding::Strip {
                at,
                index: tab_count,
            });
        }
        let state = self.state.read(cx);
        if state.has_two_editor_sides() {
            return (drag.from != at).then_some(TabLanding::Side(at));
        }
        let only_tab = tab_count == 1;
        let is_settings = state
            .editor_tabs
            .iter()
            .any(|tab| tab.id == drag.tab_id && matches!(tab.kind, EditorTabKind::Settings));
        if only_tab && is_settings {
            return None;
        }
        let third = event.bounds.size.width / 3.0;
        if inside.x < third {
            Some(TabLanding::NewSide(EditorSideAt::Left))
        } else if inside.x > third * 2.0 {
            Some(TabLanding::NewSide(EditorSideAt::Right))
        } else {
            None
        }
    }

    fn render_landing_area(&self, at: EditorSideAt, palette: SagePalette) -> Option<AnyElement> {
        let area = div()
            .absolute()
            .top(px(STRIP_HEIGHT))
            .bottom_0()
            .bg(palette.accent.opacity(LANDING_FILL))
            .border_1()
            .border_color(palette.accent);
        let area = match self.tab_landing? {
            TabLanding::Side(side) if side == at => area.left_0().right_0(),
            TabLanding::NewSide(EditorSideAt::Left) => area.left_0().w(relative(0.5)),
            TabLanding::NewSide(EditorSideAt::Right) => area.right_0().w(relative(0.5)),
            _ => return None,
        };
        let selector = || "editor-tab-landing".to_owned();
        Some(area.debug_selector(selector).into_any_element())
    }
}
