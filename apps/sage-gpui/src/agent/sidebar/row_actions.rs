//! Hover `More` menu trigger, inline rename row, and hover overlays for sidebar chat rows.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled as _, deferred, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;
use sage_ui_model::RailSessionStatus;
use sage_workbench_store::SidebarEnrichment;

use super::AgentSidebar;
use super::actions::format_relative_age;
use super::hover_popover::{ThreadHoverInfo, render_thread_hover_popover};
use super::inbox_projection::resolve_chat_brand;
use super::menus::{ChatActionTarget, ChatSubmenu, SidebarPopover};
use super::state_ops::SidebarSnapshot;
use super::usage_popover::{build_provider_quota_view, render_provider_usage_popover};
use crate::theme::SagePalette;

pub(super) struct RowStatusMark {
    pub failed: bool,
    pub attention: bool,
    pub interrupted: bool,
    pub working: bool,
    pub is_done: bool,
    pub is_active: bool,
    pub unread: bool,
    pub show_badges: bool,
}

pub(super) fn render_row_status_mark(
    chat_id: &str,
    flags: RowStatusMark,
    palette: SagePalette,
) -> AnyElement {
    if flags.failed {
        Icon::new(IconName::CircleAlert)
            .size(px(14.0))
            .text_color(palette.danger)
            .into_any_element()
    } else if flags.attention {
        Icon::new(AssetIcon::ShieldAlert)
            .size(px(14.0))
            .text_color(palette.warning)
            .into_any_element()
    } else if flags.interrupted {
        Icon::new(IconName::CircleAlert)
            .size(px(14.0))
            .text_color(if flags.unread || flags.is_active {
                palette.text_secondary
            } else {
                palette.text_muted
            })
            .into_any_element()
    } else if flags.working {
        render_equalizer(chat_id, palette).into_any_element()
    } else if flags.is_done {
        Icon::new(IconName::CircleCheck)
            .size(px(13.5))
            .text_color(if flags.is_active {
                palette.success
            } else {
                palette.text_dim
            })
            .into_any_element()
    } else if flags.unread || flags.show_badges {
        div()
            .size(px(6.0))
            .rounded_full()
            .bg(if flags.unread || flags.is_active {
                palette.accent
            } else {
                palette.text_dim
            })
            .into_any_element()
    } else {
        div().size(px(6.0)).into_any_element()
    }
}

pub(super) fn render_branch_pill(
    branch: &str,
    meta_fg: Hsla,
    palette: SagePalette,
) -> impl IntoElement {
    h_flex()
        .gap(px(3.0))
        .px(px(4.5))
        .py(px(0.5))
        .rounded(px(4.0))
        .bg(palette.fill_soft)
        .items_center()
        .min_w_0()
        .max_w(px(92.0))
        .child(
            Icon::new(AssetIcon::GitBranch)
                .size(px(10.0))
                .text_color(meta_fg),
        )
        .child(
            div()
                .truncate()
                .text_size(px(10.0))
                .text_color(palette.text_secondary)
                .child(branch.to_owned()),
        )
}

const EQUALIZER_PERIOD: Duration = Duration::from_millis(1400);
const EQUALIZER_PHASE_OFFSETS: [f32; 3] = [0.52, 0.52 - 1.0 / 3.0, 0.52 - 2.0 / 3.0];
const EQUALIZER_MIN_H: f32 = 3.5;
const EQUALIZER_MAX_H: f32 = 11.5;
const EQUALIZER_MIN_OPACITY: f32 = 0.55;
const EQUALIZER_MAX_OPACITY: f32 = 1.0;

pub fn equalizer_bar_frames(phase: f32) -> [(f32, f32); 3] {
    let base = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };
    EQUALIZER_PHASE_OFFSETS.map(|offset| {
        let wave = 0.5 + 0.5 * ((base + offset) * std::f32::consts::TAU).sin();
        let height = EQUALIZER_MIN_H + wave * (EQUALIZER_MAX_H - EQUALIZER_MIN_H);
        let opacity =
            EQUALIZER_MIN_OPACITY + wave * (EQUALIZER_MAX_OPACITY - EQUALIZER_MIN_OPACITY);
        (height, opacity)
    })
}

pub(super) fn render_equalizer(chat_id: &str, palette: SagePalette) -> impl IntoElement {
    let accent = palette.accent;
    h_flex()
        .h(px(12.0))
        .gap(px(2.0))
        .items_end()
        .with_animation(
            SharedString::from(format!("working-eq-{chat_id}")),
            Animation::new(EQUALIZER_PERIOD).repeat(),
            move |container, phase| {
                container.children(equalizer_bar_frames(phase).into_iter().map(
                    move |(height, opacity)| {
                        div()
                            .w(px(2.0))
                            .h(px(height))
                            .rounded_full()
                            .bg(accent.opacity(opacity))
                    },
                ))
            },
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
        viewport_h: f32,
        now_ms: i64,
        sidebar: &Entity<AgentSidebar>,
    ) -> AnyElement {
        let qv =
            build_provider_quota_view(brand, &snap.harnesses, snap.provider_usage.as_ref(), now_ms);
        let max_bottom = (viewport_h - 240.0).max(16.0);
        let bottom_px = match brand {
            HarnessBrand::Codex => 148.0_f32,
            HarnessBrand::Claude => 114.0_f32,
            HarnessBrand::Antigravity => 80.0_f32,
            _ => 114.0_f32,
        }
        .min(max_bottom);
        let hov_sb = sidebar.clone();
        deferred(
            div()
                .id("usage-hover-card-wrap")
                .absolute()
                .bottom(px(bottom_px))
                .left(px(52.0))
                .on_hover(move |hov: &bool, _, cx| {
                    hov_sb.update(cx, |this, cx| {
                        if *hov {
                            if this.hovered_usage_brand != Some(brand) {
                                this.hovered_usage_brand = Some(brand);
                                cx.notify();
                            }
                        } else if this.hovered_usage_brand == Some(brand) {
                            this.hovered_usage_brand = None;
                            cx.notify();
                        }
                    });
                })
                .child(render_provider_usage_popover(
                    &qv,
                    &self.state,
                    None,
                    snap.palette,
                )),
        )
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
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Failed) {
            "Failed"
        } else if vm.and_then(|v| v.attention).is_some() {
            "Needs input"
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Interrupted) {
            "Interrupted"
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

pub(super) fn render_inbox_empty_state(
    state: Entity<crate::state::WorkbenchState>,
    filtered: bool,
    palette: SagePalette,
) -> AnyElement {
    if filtered {
        v_flex()
            .px(px(10.0))
            .py(px(14.0))
            .gap(px(6.0))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("No chats match this filter."),
            )
            .child(
                div()
                    .id("sb-inbox-reset-filter")
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.accent_text)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |s, cx| {
                            s.set_inbox_display_option(
                                None,
                                None,
                                Some(SidebarEnrichment::FILTER_ALL),
                                None,
                                cx,
                            );
                        });
                    })
                    .child("Show all chats"),
            )
            .into_any_element()
    } else {
        div()
            .px(px(10.0))
            .py(px(14.0))
            .text_xs()
            .text_color(palette.text_muted)
            .child("Inbox is clear. Click New chat to start.")
            .into_any_element()
    }
}

pub(super) fn render_row_more_button(
    scope: &'static str,
    chat_id: &str,
    menu_target: ChatActionTarget,
    show_meta: bool,
    is_active: bool,
    palette: SagePalette,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    div()
        .absolute()
        .top(if show_meta { px(3.0) } else { px(5.0) })
        .right(px(4.0))
        .rounded(px(6.0))
        .bg(if is_active {
            palette.row_selected
        } else {
            palette.row_hover
        })
        .child(
            Button::new(SharedString::from(format!("act-{scope}-{chat_id}")))
                .ghost()
                .xsmall()
                .compact()
                .size(px(22.0))
                .icon(Icon::new(IconName::Ellipsis).size(px(12.5)))
                .text_color(palette.text_muted)
                .tooltip("More actions")
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let open = matches!(
                        &this.open_popover,
                        Some(SidebarPopover::ChatActions { target, .. })
                            if target.chat_id == menu_target.chat_id
                    );
                    let id = format!("sidebar-pop-chat-{}", menu_target.chat_id);
                    if crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                        &id, open, window, cx,
                    ) {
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
                    } else {
                        this.set_popover(None, window, cx);
                    }
                })),
        )
}
