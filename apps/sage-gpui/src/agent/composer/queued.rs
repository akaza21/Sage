//! Queued follow-up messages drawer (`C08`) and quiet running-turn queue hint.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, deferred, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;

use super::ComposerView;
use super::popovers::popover_shell;
use crate::state::{QueuedPrompt, WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

pub(super) fn set_textarea_value_at_end(
    ta: &Entity<gpui_component::input::TextareaState>,
    text: String,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let end = text.len();
    ta.update(cx, |state, cx| {
        state.set_value(text, window, cx);
        state.set_selected_range(end..end, cx);
    });
}

pub(super) fn replace_mention_in_draft(cur: &str, rel_path: &str) -> String {
    match cur.rfind('@') {
        Some(pos) => format!("{}@{rel_path} ", &cur[..pos]),
        None => format!("{cur}@{rel_path} "),
    }
}

pub(super) fn resolve_location_labels(s: &WorkbenchState) -> (String, Option<String>) {
    if s.is_active_project_private() {
        return ("Choose project".to_owned(), None);
    }
    let project_name = s
        .active_project
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Choose project".to_owned());
    let branch_name = s.repositories.roots.first().and_then(|r| r.branch.clone());
    (project_name, branch_name)
}

pub(super) fn render_location_strip(
    slot_tag: &str,
    project_name: &str,
    branch_name: Option<&str>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let proj_st = state.clone();
    h_flex()
        .h(px(32.0))
        .px(px(14.0))
        .gap(px(12.0))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .text_size(px(12.0))
        .text_color(palette.text_secondary)
        .child(
            h_flex()
                .gap(px(5.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child("This computer"),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-loc-proj-{slot_tag}")))
                .gap(px(5.0))
                .items_center()
                .cursor_pointer()
                .hover(|s| s.text_color(palette.text_primary))
                .on_click(move |_, _, cx| {
                    prompt_open_project_folder(proj_st.clone(), cx);
                })
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .max_w(px(220.0))
                        .truncate()
                        .child(project_name.to_owned()),
                ),
        )
        .when_some(branch_name, |strip, branch| {
            strip.child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .text_color(palette.text_muted)
                    .child(
                        Icon::new(AssetIcon::GitBranch)
                            .size(px(12.5))
                            .text_color(palette.text_muted),
                    )
                    .child(div().max_w(px(150.0)).truncate().child(branch.to_owned())),
            )
        })
}

pub(super) fn render_queued_drawer(
    queued: &[QueuedPrompt],
    chat_id: Option<&str>,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let mut drawer = v_flex()
        .mx(px(16.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded_tl(px(12.0))
        .rounded_tr(px(12.0))
        .bg(palette.subcard)
        .border_1()
        .border_b_0()
        .border_color(palette.hairline_strong)
        .child(
            h_flex()
                .h(px(22.0))
                .gap(px(6.0))
                .items_center()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Queued messages"),
                )
                .child("· Sends after the agent finishes"),
        );

    for item in queued {
        let qid = item.id;
        let send_st = state.clone();
        let del_st = state.clone();
        let cid1 = chat_id.map(str::to_owned);
        let cid2 = chat_id.map(str::to_owned);
        drawer = drawer.child(
            h_flex()
                .h(px(28.0))
                .gap(px(4.0))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child(item.text.clone()),
                )
                .child(
                    Button::new(SharedString::from(format!("q-send-{slot_tag}-{qid}")))
                        .icon(IconName::ArrowUp)
                        .ghost()
                        .xsmall()
                        .compact()
                        .tooltip("Send now")
                        .on_click(move |_, _, cx| {
                            if let Some(cid) = cid1.as_deref() {
                                send_st.update(cx, |s, cx| {
                                    s.send_queued_now(cid, qid, cx);
                                });
                            }
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("q-del-{slot_tag}-{qid}")))
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .compact()
                        .tooltip("Delete")
                        .on_click(move |_, _, cx| {
                            if let Some(cid) = cid2.as_deref() {
                                del_st.update(cx, |s, cx| {
                                    s.remove_queued_prompt(cid, qid, cx);
                                });
                            }
                        }),
                ),
        );
    }
    drawer
}

pub(super) fn render_queue_hint(palette: &SagePalette) -> impl IntoElement {
    div()
        .pt(px(6.0))
        .px(px(6.0))
        .text_size(px(11.5))
        .text_color(palette.text_muted)
        .child("Enter queues a follow-up while this turn runs")
}

pub(super) fn render_popover_anchor(
    slot_tag: &str,
    pop_kind: Option<super::ComposerPopover>,
    pop_bottom: f32,
    pop: AnyElement,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let is_right = pop_kind == Some(super::ComposerPopover::Access);
    let is_full = matches!(
        pop_kind,
        Some(super::ComposerPopover::Slash | super::ComposerPopover::Mention)
    );
    let comp = composer.clone();
    deferred(
        div()
            .id(SharedString::from(format!(
                "composer-popover-anchor-{slot_tag}"
            )))
            .absolute()
            .bottom(px(pop_bottom))
            .when(!is_right, |p| p.left(px(20.0)))
            .when(is_right || is_full, |p| p.right(px(20.0)))
            .when(!is_full, |p| p.max_w(gpui::relative(0.92)))
            .occlude()
            .on_mouse_down_out(move |ev: &gpui::MouseDownEvent, _, cx| {
                comp.update(cx, |this, cx| {
                    this.dismiss_popover_outside(ev.button, cx);
                });
            })
            .child(pop),
    )
    .with_priority(2)
}

pub(super) fn render_full_access_confirm(
    harness_name: &str,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (cancel_c, ok_st, ok_c) = (composer.clone(), state.clone(), composer.clone());
    popover_shell(palette)
        .w(px(360.0))
        .max_w_full()
        .p(px(12.0))
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.warning)
                .child("Allow full unrestricted access?"),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .whitespace_normal()
                .child(format!(
                    "{harness_name} will run shell commands and edit files without asking for approval."
                )),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(6.0))
                .pt(px(4.0))
                .child(
                    div()
                        .id(SharedString::from(format!("acc-full-no-{slot_tag}")))
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(7.0))
                        .bg(palette.fill_soft)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(palette.text_primary)
                        .on_click(move |_, _, cx| {
                            cancel_c.update(cx, |c, cx| {
                                c.confirm_full_access = false;
                                cx.notify();
                            });
                        })
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("acc-full-yes-{slot_tag}")))
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(7.0))
                        .bg(palette.warning)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_inverse)
                        .on_click(move |_, win, cx| {
                            ok_st.update(cx, |s, cx| {
                                s.selected_access_mode = Some(SessionAccessMode::FullAccess);
                                cx.notify();
                            });
                            ok_c.update(cx, |c, cx| c.close_popover(win, cx));
                        })
                        .child("Enable Full Access"),
                ),
        )
        .into_any_element()
}
