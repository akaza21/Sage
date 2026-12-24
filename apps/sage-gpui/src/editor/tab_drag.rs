use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Modifiers, Pixels, Point, Render, SharedString,
    Stateful, Subscription, Window, div, prelude::*, px, relative,
};

use sage_domain::resource::ResourceRef;

use crate::platform::TargetPlatform;
use crate::state::{EditorSideAt, EditorTab, TabLanding};
use crate::theme::SagePalette;

use super::EditorView;
use super::tab_strip::STRIP_HEIGHT;

const LANDING_FILL: f32 = 0.16;
const BESIDE_POINTER_PX: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EditorDrag {
    Tab { from: EditorSideAt, tab_id: String },
    File(ResourceRef),
}

pub(super) struct DraggedTitle {
    title: SharedString,
    grabbed_at: Point<Pixels>,
    palette: SagePalette,
    _cancel_on_escape: Subscription,
}

impl DraggedTitle {
    pub(super) fn new(
        title: SharedString,
        grabbed_at: Point<Pixels>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            title,
            grabbed_at,
            palette,
            _cancel_on_escape: cx.intercept_keystrokes(|event, window, cx| {
                if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
                    cx.stop_propagation();
                }
            }),
        }
    }
}

impl Render for DraggedTitle {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let label = div()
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
            .child(self.title.clone());
        div()
            .pl(self.grabbed_at.x + px(BESIDE_POINTER_PX))
            .pt(self.grabbed_at.y + px(BESIDE_POINTER_PX))
            .child(label)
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
        let drag = EditorDrag::Tab {
            from: at,
            tab_id: tab.id.clone(),
        };
        element
            .on_drag(drag, move |_, grabbed_at, _, cx| {
                cx.new(|cx| DraggedTitle::new(title.clone(), grabbed_at, palette, cx))
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<EditorDrag>, _, cx| {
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
        event: &DragMoveEvent<EditorDrag>,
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
                cx.listener(move |this, event: &DragMoveEvent<EditorDrag>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        let landing = this.landing_in_side(event, at, tab_count, cx);
                        this.show_tab_landing(landing, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|this, drag: &EditorDrag, window, cx| {
                let Some(landing) = this.tab_landing.take() else {
                    return;
                };
                let copy = copies_tab(window.modifiers());
                this.state.update(cx, |st, cx| match drag {
                    EditorDrag::Tab { from, tab_id } => {
                        st.move_editor_tab(*from, tab_id, landing, copy, cx);
                    }
                    EditorDrag::File(file) => st.open_where_dropped(landing, cx, |st, cx| {
                        st.open_file_tab(file.clone(), cx);
                    }),
                });
            }))
            .children(self.render_landing_area(at, palette))
    }

    fn landing_in_side(
        &self,
        event: &DragMoveEvent<EditorDrag>,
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
        let on_this_side = match drag {
            EditorDrag::Tab { from, .. } if *from == at => None,
            _ => Some(TabLanding::Side(at)),
        };
        let is_only_copy = matches!(
            state.editor_tabs.as_slice(),
            [tab] if tab.kind.exists_once()
        ) && matches!(drag, EditorDrag::Tab { .. });
        if state.has_two_editor_sides() || tab_count == 0 || is_only_copy {
            return on_this_side;
        }
        let third = event.bounds.size.width / 3.0;
        if inside.x < third {
            Some(TabLanding::NewSide(EditorSideAt::Left))
        } else if inside.x > third * 2.0 {
            Some(TabLanding::NewSide(EditorSideAt::Right))
        } else {
            on_this_side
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
