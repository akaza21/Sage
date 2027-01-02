use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;

use super::NowPage;
use super::model::{InboxItem, is_during};
use sage_gpui_core::state::{SurfacePage, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::icon_button;

const AWAY_FOR: Duration = Duration::from_secs(300);

pub(super) struct Away {
    left_at: Option<i64>,
    gone: Option<(i64, i64)>,
    task: Option<Task<()>>,
}

impl Away {
    pub(super) fn load(state: &Entity<WorkbenchState>, cx: &Context<NowPage>) -> Self {
        let runtime = state.read(cx).runtime.clone();
        let task = cx.spawn(async move |page, cx| {
            let last_seen = cx
                .background_executor()
                .spawn(async move { runtime.settings().last_seen() })
                .await;
            let _ = page.update(cx, |page, cx| match last_seen {
                Ok(last_seen) => page.came_back(last_seen, cx),
                Err(error) => tracing::warn!(%error, "last visit could not be read"),
            });
        });
        Self {
            left_at: None,
            gone: None,
            task: Some(task),
        }
    }
}

impl NowPage {
    pub(super) fn watch_absence(window: &mut Window, cx: &mut Context<Self>) -> [Subscription; 2] {
        [
            cx.observe_window_activation(window, |page, window, cx| {
                if window.is_window_active() {
                    let left_at = page.away.left_at.take();
                    page.came_back(left_at, cx);
                } else if page.away.left_at.is_none() {
                    page.away.task = Some(page.save_last_seen(cx));
                }
            }),
            cx.on_app_quit(|page, cx| {
                let saved = page.away.left_at.is_none().then(|| page.save_last_seen(cx));
                async move {
                    if let Some(saved) = saved {
                        saved.await;
                    }
                }
            }),
        ]
    }

    fn save_last_seen(&mut self, cx: &Context<Self>) -> Task<()> {
        let now = now_millis();
        self.away.left_at = Some(now);
        let runtime = self.state.read(cx).runtime.clone();
        cx.background_spawn(async move {
            if let Err(error) = runtime.settings().set_last_seen(now) {
                tracing::warn!(%error, "last visit could not be saved");
            }
        })
    }

    fn came_back(&mut self, left_at: Option<i64>, cx: &mut Context<Self>) {
        let away_ms = i64::try_from(AWAY_FOR.as_millis()).unwrap_or(i64::MAX);
        let now = now_millis();
        if let Some(left_at) = left_at.filter(|left_at| now - left_at >= away_ms) {
            self.away.gone = Some((left_at, now));
        }
        cx.notify();
    }

    pub(super) fn away_summary(&self, cx: &App) -> Option<String> {
        if !self.state.read(cx).surface_prefs.since_you_left {
            return None;
        }
        let gone = self.away.gone.filter(|_| self.model.ready)?;
        let results = self.model.finished_during(gone);
        let asked =
            self.model.inbox.iter().any(|item| {
                matches!(item, InboxItem::Request { .. }) && is_during(item.at(), gone)
            });
        if results == 0 && !asked {
            return None;
        }
        let noun = if results == 1 { "result" } else { "results" };
        Some(format!(
            "Since you left · {} in your inbox · {results} new {noun}",
            self.model.in_inbox.unwrap_or(self.model.inbox.len())
        ))
    }

    fn review_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gone) = self.away.gone.take() else {
            return;
        };
        let newest = self
            .model
            .inbox
            .iter()
            .filter(|item| is_during(item.at(), gone))
            .max_by_key(|item| item.at())
            .map(|item| item.key().to_owned());
        match newest {
            Some(key) => self.bring_to_front(&key, window, cx),
            None => self.state.update(cx, |s, cx| {
                s.open_surface_page(SurfacePage::Recents, cx);
            }),
        }
        cx.notify();
    }

    pub(super) fn render_away(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let summary = self.away_summary(cx)?;
        let (hover, row_hover) = (palette.text_primary, palette.row_hover);
        Some(
            h_flex()
                .debug_selector(|| "now-since-you-left".to_owned())
                .mt(px(6.0))
                .h(px(46.0))
                .flex_shrink_0()
                .gap(px(9.0))
                .items_center()
                .border_b_1()
                .border_color(palette.hairline)
                .text_size(ui_px(13.0))
                .text_color(palette.text_secondary)
                .child(Icon::new(AssetIcon::Clock3).size(px(14.0)).flex_shrink_0())
                .child(div().flex_1().min_w_0().truncate().child(summary))
                .child(
                    div()
                        .id("now-review-updates")
                        .debug_selector(|| "now-review-updates".to_owned())
                        .role(Role::Button)
                        .aria_label("Review updates")
                        .tab_index(0)
                        .flex_shrink_0()
                        .cursor_pointer()
                        .font_medium()
                        .text_color(palette.accent_text)
                        .hover(move |s| s.text_color(hover))
                        .focus_visible(move |s| s.text_color(hover))
                        .on_click(
                            cx.listener(|page, _, window, cx| page.review_updates(window, cx)),
                        )
                        .child("Review updates"),
                )
                .child(
                    icon_button(
                        "now-dismiss-updates",
                        Icon::new(IconName::Close).size(px(13.0)),
                        "Dismiss",
                    )
                    .tab_index(0)
                    .hover(move |s| s.bg(row_hover))
                    .focus_visible(move |s| s.bg(row_hover))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.away.gone = None;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }
}
