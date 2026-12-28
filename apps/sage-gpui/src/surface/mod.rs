mod apps;
mod archive;
mod host_filter;
mod host_popover;
mod menu_item;
mod now;
mod page;
mod page_keyboard;
mod page_menu;
mod peek;
mod projects;
mod provider_usage;
mod quota_ring;
mod rail;
mod recents;
mod row_details;
mod row_list;
mod row_parts;
mod thread_menu;
mod threads;
mod usage_popover;

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::h_flex;
use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_host_protocol::id::HostId;
use sage_workbench_store::{SurfacePreferences, UiTheme};

use self::apps::AppsPage;
use self::archive::ArchivePage;
use self::now::NowPage;
pub(crate) use self::page_menu::PageMenu;
use self::projects::{ProjectsPage, ShowThreads};
pub(crate) use self::provider_usage::{ProviderUsage, provider_usage};
pub(crate) use self::quota_ring::{
    QUOTA_RING_BRANDS, render_quota_ring, render_usage_card, toggle_usage_card, usage_card_id,
};
use self::recents::RecentsPage;
use self::row_list::ListPage;
pub(crate) use self::thread_menu::{MENU_W, thread_menu};
use self::threads::ThreadsPage;
use self::threads::filter::ProjectFilter;
pub(crate) use self::usage_popover::USAGE_CARD_W;
use crate::settings::SettingsView;
use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::DarkThemePreset;
use crate::ui::Status;

const FRAME_PAD_PX: f32 = 8.0;
const MAX_RAIL_PINS: usize = 6;
pub(crate) const AGES_CHANGE_AFTER: Duration = Duration::from_secs(60);
const RAIL_CLOSED_PX: f32 = 56.0;
const RAIL_OPEN_PX: f32 = 228.0;

const fn rail_width(open: bool) -> f32 {
    if open { RAIL_OPEN_PX } else { RAIL_CLOSED_PX }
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
    _ages: Task<()>,
    last_sig: Option<SurfaceRenderSig>,
    _subscriptions: [Subscription; 3],
}

#[derive(PartialEq)]
struct SurfaceRenderSig {
    page: SurfacePage,
    prefs: SurfacePreferences,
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
        h_flex()
            .id("surface-view-root")
            .relative()
            .size_full()
            .pr(px(FRAME_PAD_PX))
            .pb(px(FRAME_PAD_PX))
            .bg(palette.window)
            .child(self.render_rail(cx))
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
            .children(self.render_usage_popover(window, cx))
            .children(self.render_host_popover(cx))
    }
}
