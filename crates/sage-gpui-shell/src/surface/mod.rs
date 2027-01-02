mod apps;
mod archive;
mod host_filter;
mod host_popover;
mod menu_item;
mod now;
mod page;
mod page_keyboard;
mod peek;
mod projects;
mod rail;
mod recents;
mod row_details;
mod row_list;
mod row_parts;
mod threads;

pub(crate) use sage_gpui_chat::thread_menu;
pub(crate) use sage_gpui_core::surface_shared::{page_menu, provider_usage, quota_ring};

use gpui::{
    App, AppContext as _, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;
use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::chat::{SURFACE_SIDEBAR_BOUNDS, WorkbenchWindowMode};
use sage_domain::harness::HarnessBrand;
use sage_host_protocol::id::HostId;
use sage_workbench_store::{SurfacePreferences, UiTheme};

use self::apps::AppsPage;
use self::archive::ArchivePage;
use self::now::NowPage;
use self::projects::{ProjectsPage, ShowThreads};
use self::recents::RecentsPage;
use self::row_list::ListPage;
use self::threads::ThreadsPage;
use self::threads::filter::ProjectFilter;
use crate::settings::SettingsView;
use sage_gpui_core::shell_shared::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter_with_click,
};
use sage_gpui_core::state::{SURFACE_RAIL_COLLAPSED_PX, SurfacePage, WorkbenchState};
use sage_gpui_core::theme::{DarkThemePreset, SagePalette};
use sage_gpui_core::ui::Status;

const FRAME_PAD_PX: f32 = 8.0;
const MAX_RAIL_PINS: usize = 6;
pub(crate) use sage_gpui_core::workbench_shared::AGES_CHANGE_AFTER;
const RAIL_CLOSED_PX: f32 = SURFACE_RAIL_COLLAPSED_PX;
const RAIL_COLLAPSE_SNAP_PX: f32 = 120.0;

#[derive(Clone, Copy, PartialEq)]
enum RailDrag {
    Expanded(f32),
    Collapsed,
}

pub struct SurfaceView {
    state: Entity<WorkbenchState>,
    settings: Entity<SettingsView>,
    now: Entity<NowPage>,
    threads: Entity<ThreadsPage>,
    projects: Entity<ProjectsPage>,
    recents: Entity<RecentsPage>,
    archive: Entity<ArchivePage>,
    apps: Entity<AppsPage>,
    open_usage: Option<HarnessBrand>,
    host_popover_open: bool,
    rail_drag: Option<RailDrag>,
    _ages: Task<()>,
    last_sig: Option<SurfaceRenderSig>,
    _subscriptions: [Subscription; 3],
}

#[derive(PartialEq)]
struct SurfaceRenderSig {
    page: SurfacePage,
    prefs: SurfacePreferences,
    sidebar_width_bits: u32,
    theme: UiTheme,
    dark_preset: DarkThemePreset,
    device_name: String,
    active_host_id: HostId,
    host_connected: bool,
    hosts_revision: u64,
    host_records_len: usize,
    harnesses: Vec<(Option<HarnessBrand>, String, bool, bool)>,
    provider_usage: Option<ProviderUsageSummary>,
    in_inbox: usize,
    pins: Vec<PinnedThread>,
}

#[derive(PartialEq)]
struct PinnedThread {
    project_id: String,
    id: String,
    title: SharedString,
    status: Option<Status>,
}

impl SurfaceRenderSig {
    fn capture(s: &WorkbenchState) -> Option<Self> {
        (s.window_mode == WorkbenchWindowMode::Surface).then(|| Self {
            page: s.surface_page,
            prefs: s.surface_prefs,
            sidebar_width_bits: s.surface_sidebar_width.to_bits(),
            theme: s.theme,
            dark_preset: s.dark_preset,
            device_name: s.host_display_name(&s.active_host_id()),
            active_host_id: s.active_host_id(),
            host_connected: s.is_host_connected(&s.active_host_id()),
            hosts_revision: s.hosts.hosts_revision,
            host_records_len: s.hosts.records.len(),
            harnesses: s
                .harnesses
                .iter()
                .map(|h| {
                    (
                        h.brand,
                        h.install_state.clone(),
                        h.version_checking,
                        h.sign_in.is_some(),
                    )
                })
                .collect(),
            provider_usage: s.provider_usage.clone(),
            in_inbox: now::threads_in_inbox(s, host_filter::HostFilter::All).unwrap_or_default(),
            pins: s
                .thread_list()
                .rows()
                .iter()
                .filter(|row| row.thread.pinned)
                .take(MAX_RAIL_PINS)
                .map(|row| PinnedThread {
                    project_id: row.thread.project_id.clone(),
                    id: row.thread.thread_id.clone(),
                    title: s.listed_title(&row.thread).into(),
                    status: s.listed_thread_status(row),
                })
                .collect(),
        })
    }
}

impl SurfaceView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let threads = cx.new(|cx| ThreadsPage::new(state.clone(), window, cx));
        let projects = cx.new(|cx| ProjectsPage::new(state.clone(), cx));
        let apps = cx.new(|cx| AppsPage::new(state.clone(), cx));
        let _subscriptions = [
            cx.observe(&state, |this, _, cx| this.sync(cx)),
            cx.observe(&apps, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &projects,
                window,
                |this, _, ShowThreads(project_id), window, cx| {
                    this.threads.update(cx, |threads, cx| {
                        threads.show_all_in(ProjectFilter::Project(project_id.clone()), window, cx);
                    });
                    this.state.update(cx, |state, cx| {
                        state.open_surface_page(SurfacePage::Threads, cx);
                    });
                },
            ),
        ];
        let mut view = Self {
            last_sig: None,
            settings: cx.new(|cx| SettingsView::new(state.clone(), window, cx)),
            now: cx.new(|cx| NowPage::new(state.clone(), window, cx)),
            threads,
            projects,
            recents: cx.new(|cx| RecentsPage::new(state.clone(), cx)),
            archive: cx.new(|cx| ArchivePage::new(state.clone(), window, cx)),
            apps,
            state,
            open_usage: None,
            host_popover_open: false,
            rail_drag: None,
            _ages: cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor().timer(AGES_CHANGE_AFTER).await;
                    if view.update(cx, Self::redraw_ages).is_err() {
                        return;
                    }
                }
            }),
            _subscriptions,
        };
        view.sync(cx);
        view
    }

    pub(super) fn effective_rail_open(&self, cx: &App) -> bool {
        match self.rail_drag {
            Some(RailDrag::Expanded(_)) => true,
            Some(RailDrag::Collapsed) => false,
            None => self.state.read(cx).surface_prefs.show_labels,
        }
    }

    pub(super) fn effective_rail_width(&self, cx: &App) -> f32 {
        match self.rail_drag {
            Some(RailDrag::Expanded(w)) => w,
            Some(RailDrag::Collapsed) => RAIL_CLOSED_PX,
            None => self.state.read(cx).surface_rail_width(),
        }
    }

    fn drag_rail(&mut self, event: &DragMoveEvent<SplitterDrag>, cx: &mut Context<Self>) {
        if event.drag(cx).kind != SplitterKind::SurfaceSidebar {
            return;
        }
        let local_x =
            f32::from(event.event.position.x - event.bounds.origin.x) - SPLITTER_WIDTH_PX * 0.5;
        let next = if local_x < RAIL_COLLAPSE_SNAP_PX {
            RailDrag::Collapsed
        } else {
            let width = local_x.round().clamp(
                f32::from(SURFACE_SIDEBAR_BOUNDS.0),
                f32::from(SURFACE_SIDEBAR_BOUNDS.2),
            );
            RailDrag::Expanded(width)
        };
        if self.rail_drag != Some(next) {
            self.rail_drag = Some(next);
            cx.notify();
        }
    }

    fn finish_rail_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.rail_drag.take() else {
            return;
        };
        self.state.update(cx, |s, cx| match drag {
            RailDrag::Collapsed => {
                if s.surface_prefs.show_labels {
                    s.set_surface_prefs(
                        SurfacePreferences {
                            show_labels: false,
                            ..s.surface_prefs
                        },
                        cx,
                    );
                }
            }
            RailDrag::Expanded(width) => {
                if !s.surface_prefs.show_labels {
                    s.set_surface_prefs(
                        SurfacePreferences {
                            show_labels: true,
                            ..s.surface_prefs
                        },
                        cx,
                    );
                }
                s.set_surface_sidebar_width(width, cx);
                s.persist_layout();
            }
        });
        cx.notify();
    }

    fn reset_rail_width(&mut self, cx: &mut Context<Self>) {
        self.rail_drag = None;
        self.state.update(cx, |s, cx| {
            if !s.surface_prefs.show_labels {
                s.set_surface_prefs(
                    SurfacePreferences {
                        show_labels: true,
                        ..s.surface_prefs
                    },
                    cx,
                );
            }
            s.set_surface_sidebar_width(f32::from(SURFACE_SIDEBAR_BOUNDS.1), cx);
            s.persist_layout();
        });
        cx.notify();
    }

    fn render_rail_splitter(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement {
        render_vertical_splitter_with_click(
            "splitter-surface-sidebar",
            SplitterKind::SurfaceSidebar,
            self.rail_drag.is_some(),
            palette,
            Some(cx.listener(|this, click: &ClickEvent, _, cx| {
                // Only double-click resets to default width; single-click must NOT collapse.
                if click.click_count() >= 2 {
                    this.reset_rail_width(cx);
                }
            })),
        )
    }

    fn redraw_ages(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.window_mode != WorkbenchWindowMode::Surface {
            return;
        }
        match state.surface_page {
            SurfacePage::Now => App::notify(cx, self.now.entity_id()),
            SurfacePage::Threads => App::notify(cx, self.threads.entity_id()),
            SurfacePage::Recents => App::notify(cx, self.recents.entity_id()),
            _ => {}
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.window_mode == WorkbenchWindowMode::Surface && state.surface_prefs.show_labels {
            self.state
                .update(cx, |state, cx| state.ensure_thread_list(cx));
        }
        let sig = SurfaceRenderSig::capture(self.state.read(cx));
        if self.last_sig != sig {
            self.last_sig = sig;
            cx.notify();
        }
    }
}

impl SurfaceView {
    pub(crate) fn composer_focus(&self, cx: &App) -> Option<FocusHandle> {
        let state = self.state.read(cx);
        let is_shown = state.window_mode == WorkbenchWindowMode::Surface && state.shows_composer();
        is_shown.then(|| self.now.read(cx).composer_focus(cx))
    }

    fn give_keyboard_to_list(&self, page: SurfacePage, cx: &mut Context<Self>) {
        match page {
            SurfacePage::Threads => self.threads.update(cx, ThreadsPage::take_keyboard),
            SurfacePage::Projects => self.projects.update(cx, ListPage::take_keyboard),
            SurfacePage::Recents => self.recents.update(cx, ListPage::take_keyboard),
            _ => {}
        }
    }

    pub(crate) fn close_open_settings_part(&self, window: &mut Window, cx: &mut App) -> bool {
        self.settings.update(cx, |settings, cx| {
            settings.close_innermost_open_part(window, cx)
        })
    }
}

impl Render for SurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (palette, page) = (snap.palette(), snap.surface_page);
        let in_settings = page == SurfacePage::Settings;
        h_flex()
            .id("surface-view-root")
            .relative()
            .size_full()
            .when(in_settings, |root| root.pl(px(FRAME_PAD_PX)))
            .pr(px(FRAME_PAD_PX))
            .pb(px(FRAME_PAD_PX))
            .bg(palette.window)
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, _, cx| {
                this.drag_rail(event, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_rail_drag(cx);
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_rail_drag(cx)),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_rail_drag(cx)),
            )
            .when(!in_settings, |root| {
                root.child(self.render_rail(cx))
                    .child(self.render_rail_splitter(palette, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(10.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.hairline)
                    .overflow_hidden()
                    .child(match page {
                        SurfacePage::Now => self.now.clone().into_any_element(),
                        SurfacePage::Threads => self.threads.clone().into_any_element(),
                        SurfacePage::Projects => self.projects.clone().into_any_element(),
                        SurfacePage::Recents => self.recents.clone().into_any_element(),
                        SurfacePage::Archive => self.archive.clone().into_any_element(),
                        SurfacePage::Apps => self.apps.clone().into_any_element(),
                        SurfacePage::Settings => self.settings.clone().into_any_element(),
                    }),
            )
            .when(!in_settings, |root| {
                root.children(self.render_usage_popover(window, cx))
                    .children(self.render_host_popover(cx))
            })
    }
}
