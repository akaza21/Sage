//! Hover quick-action cluster (`Done`, `Split`, `Pin`, `Archive`, `More`) for sidebar chat rows.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Pixels, SharedString,
    Styled as _, deferred, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;
use sage_domain::project::AgentRailChat;
use sage_ui_model::{RailAttention, RailSessionStatus};

use super::AgentSidebar;
use super::SidebarSnapshot;
use super::actions::{
    archive_chat_with_undo, format_relative_age, open_chat_to_side_in_project, toggle_pin_chat,
};
use super::hover_popover::{ThreadHoverInfo, render_thread_hover_popover};
use super::list::resolve_chat_brand;
use super::menus::{ChatActionTarget, ChatSubmenu, SidebarPopover};
use super::usage_popover::{build_provider_quota_view, render_provider_usage_popover};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) fn render_equalizer(palette: SagePalette) -> impl IntoElement {
    h_flex()
        .h(px(12.0))
        .gap(px(2.0))
        .items_end()
        .child(
            div()
                .w(px(2.0))
                .h(px(6.0))
                .rounded_full()
                .bg(palette.accent),
        )
        .child(
            div()
                .w(px(2.0))
                .h(px(11.0))
                .rounded_full()
                .bg(palette.accent),
        )
        .child(
            div()
                .w(px(2.0))
                .h(px(8.0))
                .rounded_full()
                .bg(palette.accent),
        )
}

impl AgentSidebar {
    pub(super) fn render_rename_row(
        &self,
        pad_l: Pixels,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .min_h(px(34.0))
            .pl(pad_l)
            .pr(px(4.0))
            .gap(px(4.0))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.rename_input).xsmall()),
            )
            .child(
                Button::new("sb-ren-ok")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Check)
                    .text_color(palette.success)
                    .tooltip("Save")
                    .on_click(cx.listener(|this, _, _, cx| this.commit_rename(cx))),
            )
            .child(
                Button::new("sb-ren-no")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Close)
                    .tooltip("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.renaming_chat = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
    pub(super) fn render_usage_hover_overlay(
        &self,
        brand: HarnessBrand,
        snap: &SidebarSnapshot,
        now_ms: i64,
    ) -> AnyElement {
        let qv =
            build_provider_quota_view(brand, &snap.harnesses, snap.provider_usage.as_ref(), now_ms);
        let bottom_px = match brand {
            HarnessBrand::Codex => 148.0,
            HarnessBrand::Claude => 114.0,
            HarnessBrand::Antigravity => 80.0,
            _ => 114.0,
        };
        deferred(div().absolute().bottom(px(bottom_px)).left(px(52.0)).child(
            render_provider_usage_popover(&qv, &self.state, None, snap.palette),
        ))
        .with_priority(3)
        .into_any_element()
    }

    pub(super) fn render_thread_hover_overlay(
        &self,
        snap: &SidebarSnapshot,
        now_ms: i64,
    ) -> Option<AnyElement> {
        let hid = self.hovered_chat_id.as_deref()?;
        let (proj, chat) = snap
            .projects
            .iter()
            .chain(snap.unscoped_chats.iter())
            .flat_map(|p| p.rail_chats.iter().map(move |c| (p, c)))
            .find(|(_, c)| c.id == hid)?;
        let vm = self.rail_statuses.get(&chat.id).copied();
        let status_label = if snap.done_ids.contains(&chat.id) {
            "Done"
        } else if vm.and_then(|v| v.attention) == Some(RailAttention::Approval) {
            "Needs input"
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Working) {
            "Working"
        } else {
            "Ready to review"
        };
        let h_brand = resolve_chat_brand(chat, &snap.chat_brands, &snap.harnesses);
        let h_name = h_brand
            .and_then(|b| snap.harnesses.iter().find(|h| h.brand == Some(b)))
            .map(|h| h.name.as_str());
        let age = format_relative_age(chat.updated_at, now_ms);
        let pr = snap.pull_requests.get(&chat.id).and_then(|v| v.first());
        let pr_focused = self.hovered_pr_chat_id.as_deref() == Some(chat.id.as_str());
        let display_title = crate::shell::display_chat_title(&chat.title);
        Some(render_thread_hover_popover(
            &ThreadHoverInfo {
                title: &display_title,
                status_label,
                project_name: (!proj.name.trim().is_empty()).then_some(proj.name.as_str()),
                device_name: &snap.device_name,
                harness_name: h_name,
                harness_brand: h_brand,
                age: &age,
                pr,
                pr_focused,
                left_anchor_px: 48.0 + snap.sidebar_width + 10.0,
            },
            snap.palette,
        ))
    }
}

pub(super) struct RowQuickActionsProps<'a> {
    pub scope: &'static str,
    pub project_id: &'a str,
    pub chat: &'a AgentRailChat,
    pub is_done: bool,
    pub menu_target: ChatActionTarget,
}

pub(super) fn render_row_quick_actions(
    props: RowQuickActionsProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let RowQuickActionsProps {
        scope,
        project_id,
        chat,
        is_done,
        menu_target,
    } = props;
    let (st_done, st_side, st_pin, st_arc) =
        (state.clone(), state.clone(), state.clone(), state.clone());
    let (p_side, p_pin, p_arc) = (
        project_id.to_owned(),
        project_id.to_owned(),
        project_id.to_owned(),
    );
    let (c_done, c_side, c_pin, c_arc) = (
        chat.id.clone(),
        chat.id.clone(),
        chat.id.clone(),
        chat.id.clone(),
    );
    let t_arc = chat.title.clone();

    h_flex()
        .flex_shrink_0()
        .gap(px(1.0))
        .items_center()
        .child(
            Button::new(SharedString::from(format!("qa-done-{scope}-{}", chat.id)))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(IconName::CircleCheck).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip(if is_done { "Reopen" } else { "Mark done" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.hovered_chat_id = None;
                    st_done.update(cx, |s, cx| s.toggle_done_chat(&c_done, cx));
                })),
        )
        .child(
            Button::new(SharedString::from(format!("qa-side-{scope}-{}", chat.id)))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(AssetIcon::Columns2).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip("Open to the side")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    open_chat_to_side_in_project(&st_side, &p_side, &c_side, cx);
                }),
        )
        .child(
            Button::new(SharedString::from(format!("qa-pin-{scope}-{}", chat.id)))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(
                    Icon::new(if chat.pinned {
                        AssetIcon::PinOff
                    } else {
                        AssetIcon::Pin
                    })
                    .size(px(12.5)),
                )
                .text_color(palette.text_muted)
                .tooltip(if chat.pinned { "Unpin" } else { "Pin" })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    toggle_pin_chat(&st_pin, &p_pin, &c_pin, cx);
                }),
        )
        .child(
            Button::new(SharedString::from(format!("qa-arc-{scope}-{}", chat.id)))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(AssetIcon::Archive).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip("Archive")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.hovered_chat_id = None;
                    archive_chat_with_undo(&st_arc, &p_arc, &c_arc, &t_arc, cx);
                })),
        )
        .child(
            Button::new(SharedString::from(format!("act-{scope}-{}", chat.id)))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(IconName::Ellipsis).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip("More actions")
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let pos = (f32::from(ev.position().x), f32::from(ev.position().y));
                    this.set_popover(
                        Some(SidebarPopover::ChatActions {
                            target: menu_target.clone(),
                            submenu: ChatSubmenu::None,
                            anchor: pos,
                        }),
                        window,
                        cx,
                    );
                })),
        )
}
