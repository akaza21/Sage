mod empty_page;
mod now;
mod rail;
mod threads;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{SurfacePreferences, UiTheme};

use self::empty_page::render_empty_page;
use self::now::NowPage;
use self::threads::ThreadsPage;
use crate::settings::SettingsView;
use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::DarkThemePreset;

const FRAME_PAD_PX: f32 = 8.0;

pub struct SurfaceView {
    state: Entity<WorkbenchState>,
    settings: Entity<SettingsView>,
    now: Entity<NowPage>,
    threads: Entity<ThreadsPage>,
    open_usage: Option<HarnessBrand>,
    last_sig: Option<SurfaceRenderSig>,
    _state_sub: Subscription,
}

#[derive(PartialEq)]
struct SurfaceRenderSig {
    page: SurfacePage,
    prefs: SurfacePreferences,
    theme: UiTheme,
    dark_preset: DarkThemePreset,
    device_name: String,
    harnesses: Vec<(Option<HarnessBrand>, String, bool, bool)>,
    provider_usage: Option<ProviderUsageSummaryDto>,
}

impl SurfaceRenderSig {
    fn capture(s: &WorkbenchState) -> Option<Self> {
        (s.window_mode == WorkbenchWindowMode::Surface).then(|| Self {
            page: s.surface_page,
            prefs: s.surface_prefs,
            theme: s.theme,
            dark_preset: s.dark_preset,
            device_name: s.local_device_name().to_owned(),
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
        })
    }
}

impl SurfaceView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _state_sub = cx.observe(&state, |this, state, cx| {
            let sig = SurfaceRenderSig::capture(state.read(cx));
            if this.last_sig != sig {
                this.last_sig = sig;
                cx.notify();
            }
        });
        Self {
            last_sig: SurfaceRenderSig::capture(state.read(cx)),
            settings: cx.new(|cx| SettingsView::new(state.clone(), window, cx)),
            now: cx.new(|cx| NowPage::new(state.clone(), window, cx)),
            threads: cx.new(|cx| ThreadsPage::new(state.clone(), window, cx)),
            state,
            open_usage: None,
            _state_sub,
        }
    }
}

impl SurfaceView {
    pub(crate) fn close_open_settings_part(&self, cx: &mut App) -> bool {
        self.settings
            .update(cx, |settings, cx| settings.close_innermost_open_part(cx))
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
                    .children(render_empty_page(page, &self.state, palette))
                    .when(page == SurfacePage::Settings, |card| {
                        card.child(self.settings.clone())
                    })
                    .when(page == SurfacePage::Now, |card| {
                        card.child(self.now.clone())
                    })
                    .when(page == SurfacePage::Threads, |card| {
                        card.child(self.threads.clone())
                    }),
            )
            .children(self.render_usage_popover(window, cx))
    }
}
