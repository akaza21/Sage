mod away;
mod deck;
mod inbox_card;
mod model;
mod number_keys;
mod sections;
mod thread_rows;
mod welcome;

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, WeakEntity, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::HostId;
use sage_workbench_store::UiTheme;

use crate::surface::host_popover::{render_now_host_pill, render_now_host_popover};

use self::away::Away;
use self::inbox_card::InboxCard;
pub(super) use self::model::threads_in_inbox;
use self::model::{NowModel, recent_threads};
use crate::agent::{ChatSlot, ComposerView};
use crate::loading::render_load_error_box;
use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::{DarkThemePreset, SagePalette};

const STACK_BELOW_PX: f32 = 960.0;

#[derive(PartialEq)]
struct NowSig {
    rail_revision: u64,
    projection_revision: u64,
    threads_revision: u64,
    list_revision: u64,
    pending: Vec<String>,
    failed_sends: usize,
    done: usize,
    held: usize,
    projects: usize,
    selections: usize,
    bootstrap: (bool, bool),
    covered: bool,
    look: (UiTheme, DarkThemePreset),
    host: (HostId, String, bool, usize),
}

impl NowSig {
    fn capture(s: &WorkbenchState) -> Option<Self> {
        let shown =
            s.window_mode == WorkbenchWindowMode::Surface && s.surface_page == SurfacePage::Now;
        let active_host = s.active_host_id();
        shown.then(|| Self {
            rail_revision: s.rail_revision,
            projection_revision: s.projection_revision,
            threads_revision: s.threads_revision(),
            list_revision: s.thread_list().revision(),
            pending: s.pending_send_turns.keys().cloned().collect(),
            failed_sends: s.last_send_errors.len(),
            done: s.done_chat_ids.len(),
            held: s.open_requests.held().len(),
            projects: s.projects.len(),
            selections: s.chat_selections.len(),
            bootstrap: (s.bootstrap_loaded, s.bootstrap_error.is_some()),
            covered: s.overlay.is_some() || s.lightbox.is_some(),
            look: (s.theme, s.dark_preset),
            host: (
                active_host,
                s.host_display_name(&active_host),
                s.is_host_connected(&active_host),
                s.hosts.records.len(),
            ),
        })
    }
}

pub(super) struct NowPage {
    state: Entity<WorkbenchState>,
    composer: Entity<ComposerView>,
    sig: Option<NowSig>,
    model: NowModel,
    read_marks: Option<HashMap<String, i64>>,
    read_marks_load: Option<Task<()>>,
    order: Vec<String>,
    order_settled: bool,
    picked: Option<String>,
    cards: HashMap<String, Entity<InboxCard>>,
    leaving: Option<(Entity<InboxCard>, Task<()>)>,
    scroll: ScrollHandle,
    deck_turns: usize,
    deck_backwards: bool,
    running_expanded: bool,
    away: Away,
    focus: FocusHandle,
    number_down: Option<usize>,
    numbers_off: bool,
    host_popover_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl NowPage {
    pub(super) fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).textarea_focus_handle(cx)
    }

    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            ComposerView::new(
                state.clone(),
                ChatSlot::NewThread,
                WeakEntity::new_invalid(),
                window,
                cx,
            )
        });
        let mut subscriptions = vec![
            cx.observe_in(&state, window, |page, _, window, cx| page.sync(window, cx)),
            cx.on_focus_lost(window, Self::take_focus),
        ];
        subscriptions.extend(Self::watch_absence(window, cx));
        let mut page = Self {
            away: Away::load(&state, cx),
            state,
            composer,
            sig: None,
            model: NowModel::default(),
            read_marks: None,
            read_marks_load: None,
            order: Vec::new(),
            order_settled: false,
            picked: None,
            cards: HashMap::new(),
            leaving: None,
            scroll: ScrollHandle::new(),
            deck_turns: 0,
            deck_backwards: false,
            running_expanded: false,
            focus: cx.focus_handle(),
            number_down: None,
            numbers_off: false,
            host_popover_open: false,
            _subscriptions: subscriptions,
        };
        page.sync(window, cx);
        cx.defer_in(window, Self::follow_idle_focus);
        page
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sig = NowSig::capture(self.state.read(cx));
        if sig == self.sig {
            return;
        }
        let before = std::mem::replace(&mut self.sig, sig);
        let Some(sig) = &self.sig else {
            self.picked = None;
            self.take_selected(cx);
            if let Some(card) = self.front_card().cloned() {
                card.update(cx, |card, _| card.hovered = false);
            }
            return;
        };
        if sig.covered {
            self.take_selected(cx);
        }
        let uncovered = before.as_ref().is_none_or(|before| before.covered) && !sig.covered;
        let look_changed = before.as_ref().is_none_or(|before| before.look != sig.look);
        let rail_changed = before.is_none_or(|before| before.rail_revision != sig.rail_revision);
        self.state.update(cx, |s, cx| {
            if uncovered {
                s.refresh_new_thread_defaults();
            }
            let threads: Vec<_> = recent_threads(s)
                .into_iter()
                .map(|(project, chat)| (project.to_owned(), chat.id.clone()))
                .collect();
            let threads = threads.iter();
            s.ensure_thread_list(cx);
            s.ensure_threads(threads.map(|(p, c)| (p.as_str(), c.as_str())), cx);
        });
        if rail_changed {
            self.load_read_marks(window, cx);
        }
        self.rebuild(window, cx);
        if look_changed {
            cx.notify();
        }
        if uncovered {
            cx.defer_in(window, |page, window, cx| {
                if page.state.update(cx, |s, _| s.take_new_thread_focus()) {
                    let composer = page.composer.read(cx).textarea_focus_handle(cx);
                    window.focus(&composer, cx);
                } else {
                    page.take_idle_focus(window, cx);
                }
            });
        }
    }

    fn load_read_marks(&mut self, window: &Window, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        self.read_marks_load = Some(cx.spawn_in(window, async move |page, cx| {
            let marks = cx
                .background_executor()
                .spawn(async move { runtime.settings().chat_read_marks() })
                .await;
            let _ = page.update_in(cx, |page, window, cx| {
                match marks {
                    Ok(loaded) => {
                        let marks = loaded.marks.into_iter();
                        let marks = marks.map(|mark| (mark.chat_id, mark.read_through));
                        page.read_marks = Some(marks.collect());
                    }
                    Err(error) => {
                        tracing::warn!(%error, "read marks could not be loaded");
                        page.read_marks.get_or_insert_default();
                    }
                }
                page.rebuild(window, cx);
            });
        }));
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = NowModel::build(self.state.read(cx), self.read_marks.as_ref());
        if self.model == model {
            return;
        }
        let was_welcome = self.model.ready && !self.model.has_threads;
        let front = self.front_card();
        let typing = front.is_some_and(|card| card.read(cx).has_focus(window, cx));
        if model.error.is_some() && typing {
            self.set_numbers(false, cx);
        }
        let before = std::mem::replace(&mut self.model, model);
        self.sync_deck(&before, window, cx);
        if self.is_welcome() && !was_welcome && self.state.read(cx).overlay.is_none() {
            let composer = self.composer.read(cx).textarea_focus_handle(cx);
            window.focus(&composer, cx);
        }
        cx.notify();
    }

    fn is_welcome(&self) -> bool {
        self.model.ready && !self.model.has_threads && self.model.error.is_none()
    }

    fn render_title(
        &self,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let scope = |icon: AssetIcon, label: &str| {
            h_flex()
                .min_w_0()
                .gap(px(7.0))
                .items_center()
                .child(Icon::new(icon).size(px(14.0)).flex_shrink_0())
                .child(div().min_w_0().truncate().child(label.to_owned()))
        };
        let host_pill = render_now_host_pill(
            &self.state,
            self.model.host_id,
            self.model.device.clone(),
            self.host_popover_open,
            palette,
            |this: &mut Self, open, _| this.host_popover_open = open,
            cx,
        );
        h_flex()
            .justify_between()
            .gap(px(24.0))
            .items_center()
            .child(page_title("Now", palette))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(12.0))
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(palette.text_secondary)
                    .child(scope(AssetIcon::Folder, &self.model.scope))
                    .child(div().w(px(1.0)).h(px(14.0)).bg(palette.hairline_strong))
                    .child(host_pill),
            )
    }

    fn render_error(&self, palette: SagePalette) -> Option<AnyElement> {
        let error = self.model.error.as_ref()?;
        let state = self.state.clone();
        Some(render_load_error_box(
            "now-load-error",
            format!("Your threads could not be loaded: {error}"),
            palette,
            Some(Box::new(move |cx: &mut App| {
                state.update(cx, |s, cx| {
                    s.retry_bootstrap_for_active_host(cx);
                    cx.notify();
                });
            })),
        ))
    }

    fn render_dock(&self, palette: &SagePalette) -> impl IntoElement + use<> {
        v_flex()
            .relative()
            .flex_shrink_0()
            .w_full()
            .child(
                div()
                    .absolute()
                    .top(px(-28.0))
                    .left_0()
                    .right_0()
                    .h(px(28.0))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(palette.card.opacity(0.0), 0.0),
                        linear_color_stop(palette.card, 1.0),
                    )),
            )
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(744.0))
                    .mx_auto()
                    .child(
                        div()
                            .px(px(24.0))
                            .text_size(px(12.5))
                            .font_medium()
                            .text_color(palette.text_secondary)
                            .child("New thread"),
                    )
                    .child(self.composer.clone()),
            )
    }
}

fn page_title(title: &'static str, palette: &SagePalette) -> gpui::Div {
    div()
        .flex_shrink_0()
        .text_size(px(30.0))
        .line_height(px(38.0))
        .font_semibold()
        .text_color(palette.text_primary)
        .child(title)
}

impl Render for NowPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (palette, show_labels) = (snap.palette(), snap.surface_prefs.show_labels);
        let page = v_flex()
            .debug_selector(|| "surface-page-now".to_owned())
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|page, _, _, cx| page.set_numbers(true, cx)))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up));
        let host_pop = render_now_host_popover(
            &self.state,
            self.host_popover_open,
            &palette,
            |this: &mut Self, open| this.host_popover_open = open,
            cx,
        );
        if self.is_welcome() {
            return page
                .child(self.render_welcome(&palette, cx))
                .children(host_pop);
        }
        let width = f32::from(window.viewport_size().width);
        let rail = if show_labels { 228.0 } else { 56.0 };
        let stacked = width - rail < STACK_BELOW_PX;
        let narrow = self.model.only_running().is_some();
        page.child(
            div()
                .id("now-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(if narrow { 816.0 } else { 1136.0 }))
                        .mx_auto()
                        .px(px(28.0))
                        .pt(px(36.0))
                        .pb(px(36.0))
                        .child(self.render_title(&palette, cx))
                        .map(|column| match self.render_error(palette) {
                            Some(error) => column.child(div().mt(px(24.0)).child(error)),
                            None => column
                                .children(self.render_away(&palette, cx))
                                .child(self.render_columns(stacked, &palette, cx)),
                        }),
                ),
        )
        .child(self.render_dock(&palette))
        .children(host_pop)
    }
}
