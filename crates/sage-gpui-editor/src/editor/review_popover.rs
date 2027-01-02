use gpui::{App, Context, Entity, Pixels, Subscription, Window, div, prelude::*, px};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::{EditorChatPopoverMode, HarnessMark};

use super::review_parts::{render_pill, set_popover_mode};
use super::slots::EditorChatSlot;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::harness_mark;
use sage_gpui_core::ui::{ghost_icon_button, words};
use sage_gpui_core::workbench_shared::EDITOR_CHAT_WIDTH;

const FLOATING_HEIGHT: Pixels = px(420.0);
const FLOATING_HEIGHT_WITH_REQUEST: Pixels = px(640.0);
const AROUND_FLOATING_CHAT: Pixels = px(100.0);

pub(super) struct ReviewPopover {
    state: Entity<WorkbenchState>,
    chat: Option<EditorChatSlot>,
    _state_sub: Subscription,
}

impl ReviewPopover {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        chat: Option<EditorChatSlot>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            chat,
            _state_sub: state_sub,
        }
    }

    pub(super) fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|slot| (slot.has_keyboard)(window, cx))
    }
}

impl Render for ReviewPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = self.state.read(cx);
        let palette = st.palette();
        let Some((chat_id, mode)) = st.editor_chat() else {
            return div().into_any_element();
        };
        let title = st.shown_chat_title(chat_id);
        let mut requests = st.open_requests.list().iter();
        let floating_height = if requests.any(|open| open.item.chat_id.as_str() == chat_id) {
            FLOATING_HEIGHT_WITH_REQUEST
        } else {
            FLOATING_HEIGHT
        };
        let mark = st.harness_for_chat(chat_id).map_or_else(
            || HarnessMark::from_harness(None, &title, None),
            |harness| HarnessMark::from_harness(harness.brand, &harness.name, Some(&harness.id)),
        );
        let mark = harness_mark(&mark, 14.0, &palette);
        let (other_mode, other_icon, other_label) = match mode {
            EditorChatPopoverMode::Closed => return div().into_any_element(),
            EditorChatPopoverMode::Pill => {
                return render_pill(&self.state, mark, title, palette, cx);
            }
            EditorChatPopoverMode::Docked => (
                EditorChatPopoverMode::Floating,
                IconName::WindowRestore,
                "Float",
            ),
            EditorChatPopoverMode::Floating => (
                EditorChatPopoverMode::Docked,
                IconName::PanelRight,
                "Dock right",
            ),
        };
        let mode_button = |id, icon, label, mode| {
            let state = self.state.clone();
            ghost_icon_button(id, icon, label)
                .on_click(move |_, _, cx| set_popover_mode(&state, mode, cx))
        };
        let state = self.state.clone();
        let header = h_flex()
            .h(px(35.0))
            .flex_shrink_0()
            .pl(px(12.0))
            .pr(px(6.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(palette.hairline)
            .child(mark)
            .child(
                words(13.0, palette.text_primary, title)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_medium(),
            )
            .child(
                ghost_icon_button(
                    "rev-pop-open",
                    AssetIcon::ArrowUpRight,
                    super::review_parts::BACK_TO_AGENT_LABEL,
                )
                .debug_selector(|| "rev-pop-open".to_owned())
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| state.open_editor_chat_in_agent(cx));
                }),
            )
            .child(mode_button(
                "rev-pop-swap",
                other_icon,
                other_label,
                other_mode,
            ))
            .child(mode_button(
                "rev-pop-pill",
                IconName::Minimize,
                "Minimize to pill",
                EditorChatPopoverMode::Pill,
            ))
            .child(mode_button(
                "rev-pop-close",
                IconName::Close,
                "Hide chat",
                EditorChatPopoverMode::Closed,
            ));
        let card = v_flex()
            .debug_selector(|| "editor-chat".to_owned())
            .relative()
            .occlude()
            .overflow_hidden()
            .border_1()
            .child(header)
            .when_some(self.chat.as_ref(), |card, slot| {
                card.child(div().flex_1().min_h_0().child((slot.render)(window, cx)))
            })
            .children(sage_gpui_core::walkthrough::track_walkthrough_anchor(
                sage_gpui_core::walkthrough::WalkthroughAnchor::EditorReviewCompanion,
                cx,
            ));
        if mode == EditorChatPopoverMode::Docked {
            card.size_full()
                .rounded(px(8.0))
                .bg(palette.card)
                .border_color(palette.hairline)
                .into_any_element()
        } else {
            card.w(px(EDITOR_CHAT_WIDTH))
                .h(floating_height.min(window.viewport_size().height - AROUND_FLOATING_CHAT))
                .rounded(px(10.0))
                .bg(palette.popover)
                .border_color(palette.hairline_strong)
                .shadow_lg()
                .into_any_element()
        }
    }
}
