use std::time::Duration;

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window,
    div, px,
};
use gpui_component::h_flex;
use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};
use sage_core::time::now_millis;

use crate::agent::widgets::conversation_column;
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

const MAX_SHOWN: usize = 3;

#[derive(IntoElement)]
pub(super) struct SessionNotices {
    newest_first: Vec<SessionNotice>,
    next_reset: Option<i64>,
    palette: SagePalette,
}

impl SessionNotices {
    pub(super) fn of(
        chat: &LoadedChat,
        state: &WorkbenchState,
        chat_key: &str,
        palette: SagePalette,
    ) -> Option<Self> {
        let now = now_millis();
        let is_true = |notice: &&SessionNotice| {
            let text = notice.text.as_str();
            !notice.diagnostic
                && !(notice.level == SessionNoticeLevel::Info && notice.usage_limit.is_some())
                && reset_time(notice).is_none_or(|reset| reset > now)
                && (!text.starts_with(sage_acp_core::CODEX_REFUSES_EDITS_START)
                    || state.codex_refuses_edits_in(chat_key))
                && text
                    .strip_suffix(crate::runtime::FORGETS_EARLIER_MESSAGES)
                    .is_none_or(|name| {
                        (state.harness_for_chat(chat_key))
                            .is_none_or(|harness| harness.name == name)
                    })
        };
        let notices = chat.page.session_notices.iter().rev().filter(is_true);
        let newest_first: Vec<_> = notices.take(MAX_SHOWN).cloned().collect();
        let next_reset = newest_first.iter().filter_map(reset_time).min();
        (!newest_first.is_empty()).then_some(Self {
            newest_first,
            next_reset,
            palette,
        })
    }
}

fn reset_time(notice: &SessionNotice) -> Option<i64> {
    let resets_at = notice.usage_limit.as_ref()?.resets_at?;
    Some(resets_at.saturating_mul(1_000))
}

fn draw_again_at(reset: i64, window: &mut Window, cx: &mut App) {
    let id = format!("usage-limit-reset-{reset}");
    window.use_keyed_state(id, cx, |_, cx| {
        let left = u64::try_from(reset.saturating_sub(now_millis())).unwrap_or_default();
        let wait = Duration::from_millis(left) + Duration::from_secs(1);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
    });
}

impl RenderOnce for SessionNotices {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(reset) = self.next_reset {
            draw_again_at(reset, window, cx);
        }
        let palette = self.palette;
        let rows = self.newest_first.into_iter().map(|notice| {
            let tone = match notice.level {
                SessionNoticeLevel::Error => palette.danger,
                SessionNoticeLevel::Warning => palette.warning,
                SessionNoticeLevel::Info => palette.text_muted,
            };
            h_flex()
                .px(px(10.0))
                .py(px(5.0))
                .gap(px(7.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .child(div().size(px(6.0)).rounded_full().bg(tone).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .text_color(palette.text_secondary)
                        .child(notice.text.as_str().to_owned()),
                )
        });
        conversation_column()
            .flex()
            .flex_col()
            .debug_selector(|| "session-notices-strip".into())
            .pb(px(4.0))
            .gap(px(4.0))
            .children(rows)
    }
}
