use std::collections::HashMap;

use gpui::{
    Action, AnyElement, App, Context, DragMoveEvent, Entity, Window, div, prelude::*, px, relative,
};
use gpui_component::{h_flex, v_flex};

use crate::shell::splitter::{SplitterDrag, SplitterKind, render_vertical_splitter_with_click};
use crate::state::{EditorSideAt, EditorTabKind, SideCommand};
use crate::theme::SagePalette;

use super::EditorView;
use super::diff_tab::DiffTabView;
use super::review_bar::render_review_bar;
use super::status_bar::ActiveTabMeta;
use super::tab_strip::StripPlace;

const MIN_SIDE_WIDTH: f32 = 220.0;
const BOTH_SIDES_MIN_WIDTH: f32 = 520.0;

#[derive(Debug, Clone, Copy, PartialEq, Action)]
#[action(namespace = sage_editor, no_json)]
pub struct RunSideCommand(pub SideCommand);

pub(super) type SideTab = (EditorSideAt, String);

pub(super) const fn side_name(at: EditorSideAt) -> &'static str {
    match at {
        EditorSideAt::Left => "left",
        EditorSideAt::Right => "right",
    }
}

pub(super) fn keep_views_of_moved_tabs<V>(
    views: &mut HashMap<SideTab, V>,
    is_open: impl Fn(&SideTab) -> bool,
    mut moved_to: impl FnMut(&mut V, EditorSideAt),
) {
    let moved: Vec<SideTab> = views
        .keys()
        .filter(|(at, id)| {
            let there = (at.other(), id.clone());
            !is_open(&(*at, id.clone())) && is_open(&there) && !views.contains_key(&there)
        })
        .cloned()
        .collect();
    for (at, id) in moved {
        if let Some(mut view) = views.remove(&(at, id.clone())) {
            moved_to(&mut view, at.other());
            views.insert((at.other(), id), view);
        }
    }
}

pub(super) fn keep_comments_of_joined_tabs(
    views: &mut HashMap<SideTab, Entity<DiffTabView>>,
    is_open: impl Fn(&SideTab) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    let joined: Vec<SideTab> = views
        .iter()
        .filter(|(tab, view)| !is_open(tab) && view.read(cx).has_unsent_comment(cx))
        .map(|((at, id), _)| (at.other(), id.clone()))
        .filter(|there| is_open(there) && views.contains_key(there))
        .collect();
    for there in joined {
        let Some(left) = views.remove(&(there.0.other(), there.1.clone())) else {
            continue;
        };
        match views.get(&there) {
            Some(kept) if kept.read(cx).has_unsent_comment(cx) => {
                kept.clone()
                    .update(cx, |kept, cx| kept.add_comment_of(&left, window, cx));
            }
            _ => {
                views.insert(there, left);
            }
        }
    }
}

impl EditorView {
    pub(super) fn use_side(&self, at: EditorSideAt, cx: &mut Context<Self>) {
        self.state.update(cx, |st, cx| st.use_editor_side(at, cx));
    }

    fn send_keyboard_to_active_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (at, requests) = (state.active_editor_side(), state.editor_focus_requests());
        let tab_id = state.active_editor_tab_id.clone();
        let asked = std::mem::replace(&mut self.focus_requests, requests) != requests;
        let left_side = std::mem::replace(&mut self.keyboard_side, at);
        let left_behind =
            left_side != at && self.side_focus[left_side as usize].contains_focused(window, cx);
        if !asked && !left_behind {
            return;
        }
        let shows_settings = tab_id.as_deref() == Some("settings");
        let tab = tab_id.map(|id| (at, id));
        let code = tab.as_ref().and_then(|tab| self.code_tabs.get(tab));
        let diff = tab.as_ref().and_then(|tab| self.diff_tabs.get(tab));
        if let Some((view, _)) = code {
            let view = view.clone();
            cx.defer(move |cx| view.update(cx, |view, cx| view.focus_editor(cx)));
        } else if let Some(view) = diff {
            let focus = view.read(cx).focus.clone();
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        } else if let Some(settings) = self.settings_tab.clone().filter(|_| shows_settings) {
            settings.update(cx, |settings, cx| settings.focus_search(window, cx));
        } else if self.shows_center(window, cx) {
            window.focus(&self.side_focus[at as usize], cx);
        }
    }

    pub(super) fn render_sides(
        &mut self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, ActiveTabMeta) {
        self.is_side_width_dragged &= cx.has_active_drag();
        self.tab_landing.take_if(|_| !cx.has_active_drag());
        let state = self.state.read(cx);
        let draws_both = state.draws_both_editor_sides();
        let has_two = state.has_two_editor_sides();
        let left_share = state.left_editor_share();
        let mut sides = state.shown_editor_sides();
        sides.retain(|side| draws_both || side.is_active);

        let mut active_meta = ActiveTabMeta::default();
        let last = sides.len() - 1;
        let mut drawn = Vec::with_capacity(sides.len());
        for (index, side) in sides.iter().enumerate() {
            let (body, meta) = self.side_body(side, palette, window, cx);
            if side.is_active {
                active_meta = meta;
            }
            let place = StripPlace {
                is_first: index == 0,
                is_last: index == last,
                hides_other_side: has_two && !draws_both,
            };
            let strip = self.render_tab_strip(side, place, palette, window, cx);
            let at = side.at;
            let active_tab = side
                .tabs
                .iter()
                .find(|tab| Some(&tab.id) == side.active_tab_id.as_ref());
            let review_bar = active_tab
                .filter(|tab| matches!(tab.kind, EditorTabKind::Review { .. }))
                .and_then(|_| render_review_bar(&self.state, palette, cx));
            drawn.push(
                v_flex()
                    .id(side_name(at))
                    .relative()
                    .debug_selector(move || format!("editor-side-{}", side_name(at)))
                    .track_focus(&self.side_focus[at as usize])
                    .h_full()
                    .when(draws_both, |this| this.min_w(px(MIN_SIDE_WIDTH)))
                    .map(|this| match (draws_both, at) {
                        (true, EditorSideAt::Left) => this.w(relative(left_share)),
                        _ => this.flex_1().min_w_0(),
                    })
                    .when(draws_both && at == EditorSideAt::Right, |this| {
                        this.border_l_1().border_color(palette.hairline)
                    })
                    .overflow_hidden()
                    .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        this.use_side(at, cx);
                    }))
                    .child(strip)
                    .children(review_bar)
                    .child(div().flex_1().min_h_0().w_full().child(body))
                    .map(|element| self.droppable_side(element, at, side.tabs.len(), palette, cx)),
            );
        }
        self.send_keyboard_to_active_side(window, cx);

        let mut drawn = drawn.into_iter();
        let sides = h_flex()
            .size_full()
            .relative()
            .on_drag_move(cx.listener(Self::drag_side_width))
            .on_drag_move(cx.listener(Self::drag_tab_out_of_sides))
            .child(self.side_width_probe(cx))
            .children(drawn.next())
            .when(draws_both, |this| {
                this.child(self.render_side_splitter(palette))
            })
            .children(drawn);
        (sides.into_any_element(), active_meta)
    }

    fn render_side_splitter(&self, palette: SagePalette) -> impl IntoElement {
        let state = self.state.clone();
        render_vertical_splitter_with_click(
            "splitter-editor-sides",
            SplitterKind::EditorSides,
            self.is_side_width_dragged,
            palette,
            Some(
                move |click: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    if click.click_count() == 2 {
                        state.update(cx, |st, cx| {
                            st.run_side_command(SideCommand::EvenWidths, cx);
                        });
                    }
                },
            ),
        )
    }

    fn drag_side_width(
        &mut self,
        event: &DragMoveEvent<SplitterDrag>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).kind != SplitterKind::EditorSides {
            return;
        }
        let width = f32::from(event.bounds.size.width);
        let left = f32::from(event.event.position.x - event.bounds.origin.x);
        let least = (MIN_SIDE_WIDTH / width).min(0.5);
        let share = (left / width).clamp(least, 1.0 - least);
        self.state
            .update(cx, |st, _| st.set_left_editor_share(share));
        self.is_side_width_dragged = true;
        cx.notify();
    }

    fn side_width_probe(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.clone();
        let fits_now = state.read(cx).both_editor_sides_fit();
        gpui::canvas(
            move |bounds, _, cx| {
                let fits = bounds.size.width >= px(BOTH_SIDES_MIN_WIDTH);
                if fits != fits_now {
                    cx.defer(move |cx| {
                        state.update(cx, |st, cx| {
                            st.set_both_editor_sides_fit(fits);
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}
