//! Real Pinned Apps and active-project chat lists for the `New tab` launcher (`R07`).

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_workbench_store::PinnedAppRecord;

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentRightPane;

pub(super) fn render_pinned_apps(
    pinned_apps: &[PinnedAppRecord],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let mut section = v_flex().gap(px(4.0));
    if pinned_apps.is_empty() {
        return section.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("No pinned URLs yet — enter a URL above."),
        );
    }
    for (idx, app) in pinned_apps.iter().take(8).enumerate() {
        let url = app.url.clone();
        let ent = cx.entity();
        section = section.child(
            h_flex()
                .id(SharedString::from(format!("rp-nt-pin-{idx}")))
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, window, cx| {
                    let target = url.clone();
                    ent.update(cx, |pane, cx| pane.open_preview_url(target, window, cx));
                })
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(14.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child(app.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(app.url.clone()),
                ),
        );
    }
    section
}

pub(super) fn render_active_chats(
    pane: &AgentRightPane,
    s: &WorkbenchState,
    p: &SagePalette,
) -> Option<Div> {
    let active_container = s
        .active_project
        .as_ref()
        .map(|proj| proj.id.as_str())
        .and_then(|pid| s.all_chat_containers().find(|c| c.id == pid))
        .or_else(|| {
            let cid = s.active_chat_id.as_deref()?;
            s.all_chat_containers()
                .find(|c| c.rail_chats.iter().any(|ch| ch.id == cid))
        });
    let proj = active_container?;
    let chats: Vec<(String, String, String)> = proj
        .rail_chats
        .iter()
        .map(|c| {
            (
                proj.id.clone(),
                c.id.clone(),
                crate::shell::display_chat_title(&c.title),
            )
        })
        .take(5)
        .collect();
    if chats.is_empty() {
        return None;
    }
    let mut list = v_flex().gap(px(2.0));
    for (pid, cid, title) in chats {
        let st_jump = pane.state.clone();
        let on = s.active_chat_id.as_deref() == Some(cid.as_str());
        let row_id = SharedString::from(format!("rp-nt-chat-{cid}"));
        list = list.child(
            h_flex()
                .id(row_id)
                .h(px(34.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, _, cx| {
                    let project_id = pid.clone();
                    let chat_id = cid.clone();
                    st_jump.update(cx, |s, cx| {
                        if s.select_chat_in_project(&project_id, chat_id, cx) {
                            s.open_right_pane_lens(RightPaneLens::Changes, cx);
                        }
                    });
                })
                .child(div().size(px(7.0)).rounded_full().bg(if on {
                    p.accent
                } else {
                    p.text_dim
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.accent_text)
                        .child("Jump"),
                ),
        );
    }
    Some(list)
}
