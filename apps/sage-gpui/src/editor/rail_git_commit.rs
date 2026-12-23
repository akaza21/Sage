//! Message box and Commit button, the bar of a merge or rebase, and the question about staging all.

use gpui::{
    AnyElement, Context, Focusable as _, FontWeight, Role, SharedString, Window, div, prelude::*,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;

use crate::theme::SagePalette;

use super::git_rules::{
    ExclusiveSequence, PrimaryTransport, can_start_commit, exclusive_sequence, has_conflicts,
    primary_transport_action,
};
use super::rail::EditorRail;
use super::rail_git::GitRailState;

pub(super) fn render_commit(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    window: &Window,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let seq = exclusive_sequence(root);
    let mut box_el = v_flex().pl(px(12.0)).pr(px(8.0)).py(px(4.0)).gap(px(4.0));

    if let Some(active_seq) = seq {
        let conflicted = has_conflicts(root);
        let rid_cont = rid.clone();
        let rid_abort = rid.clone();
        let status_txt = if conflicted {
            format!("Resolve conflicts to continue {}.", active_seq.label())
        } else {
            format!("{} in progress.", active_seq.label())
        };
        box_el = box_el.child(
            v_flex()
                .p_1p5()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.accent_surface)
                .child(div().text_xs().text_color(p.text_primary).child(status_txt))
                .child(
                    h_flex()
                        .gap_1()
                        .when(active_seq != ExclusiveSequence::Merge, |r| {
                            r.child(
                                Button::new(("scm-seq-cont", root_idx))
                                    .xsmall()
                                    .primary()
                                    .disabled(git.busy || conflicted)
                                    .label(format!("Continue {}", active_seq.label()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git.continue_sequence(
                                            &this.state,
                                            rid_cont.clone(),
                                            active_seq,
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .child(
                            Button::new(("scm-seq-abort", root_idx))
                                .xsmall()
                                .danger()
                                .disabled(git.busy)
                                .label(format!("Abort {}", active_seq.label()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git.abort_sequence(
                                        &this.state,
                                        rid_abort.clone(),
                                        active_seq,
                                        cx,
                                    );
                                })),
                        ),
                ),
        );
    }

    if let Some(commit_box) = git.commit_boxes.get(&rid) {
        let message = &commit_box.message;
        let focused = message.focus_handle(cx).is_focused(window);
        box_el = box_el.child(
            div()
                .min_h(px(26.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(p.input_bg)
                .border_1()
                .border_color(if focused { p.accent } else { p.hairline_strong })
                .debug_selector(|| "scm-message".to_owned())
                .child(
                    Textarea::new(message)
                        .small()
                        .appearance(false)
                        .text_size(px(13.0))
                        .p_0(),
                ),
        );
    }
    box_el = box_el.child(render_main_button(git, root_idx, root, p, cx));

    if git.confirm_smart_commit_root.as_deref() == Some(rid.as_str()) {
        let rid_sc = rid.clone();
        box_el = box_el.child(
            v_flex()
                .p_1p5()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline_strong)
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("No staged changes. Stage all and commit?"),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(("scm-smart-ok", root_idx))
                                .xsmall()
                                .primary()
                                .disabled(git.busy)
                                .label("Stage & Commit")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git.commit_root(&this.state, rid_sc.clone(), true, cx);
                                })),
                        )
                        .child(
                            Button::new(("scm-smart-no", root_idx))
                                .xsmall()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git.confirm_smart_commit_root = None;
                                    cx.notify();
                                })),
                        ),
                ),
        );
    }

    box_el.into_any_element()
}

fn render_main_button(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let transport = primary_transport_action(root).filter(|_| root.changes.is_empty());
    let (icon, label, possible): (Icon, SharedString, bool) = match &transport {
        Some(PrimaryTransport::Publish { .. }) => {
            (AssetIcon::CloudUpload.into(), "Publish Branch".into(), true)
        }
        Some(PrimaryTransport::Push { ahead, .. }) => {
            let label = format!("Push {ahead}↑");
            (AssetIcon::RefreshCw.into(), label.into(), true)
        }
        Some(PrimaryTransport::Pull { behind }) => {
            let label = format!("Pull {behind}↓");
            (AssetIcon::RefreshCw.into(), label.into(), true)
        }
        Some(PrimaryTransport::SyncDiverged { ahead, behind }) => {
            let label = format!("Diverged {behind}↓ {ahead}↑, sync manually");
            (AssetIcon::RefreshCw.into(), label.into(), false)
        }
        None => {
            let label = if git.committing {
                "Committing…"
            } else if exclusive_sequence(root) == Some(ExclusiveSequence::Merge) {
                "Commit Merge"
            } else {
                "Commit"
            };
            (IconName::Check.into(), label.into(), can_start_commit(root))
        }
    };
    let is_second_click = transport.is_some() && git.just_committed.is_some();
    let ready = possible && !git.busy && !is_second_click;
    h_flex()
        .id(("scm-commit-btn", root_idx))
        .debug_selector(|| "scm-commit".to_owned())
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(26.0))
        .mb(px(2.0))
        .justify_center()
        .gap(px(6.0))
        .rounded(px(4.0))
        .bg(p.text_primary)
        .text_color(p.text_inverse)
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .border_1()
        .border_color(p.text_primary)
        .when(!ready, |button| button.opacity(0.4))
        .when(ready, |button| {
            button
                .tab_index(0)
                .focus_visible(move |button| button.border_color(p.accent))
                .cursor_pointer()
                .hover(|button| button.opacity(0.92))
                .on_click(cx.listener(move |rail, _, window, cx| {
                    let (git, state) = (&mut rail.git, &rail.state);
                    match &transport {
                        Some(PrimaryTransport::Pull { .. }) => {
                            git.pull_root(state, rid.clone(), cx)
                        }
                        Some(
                            PrimaryTransport::Push { remote, .. }
                            | PrimaryTransport::Publish { remote },
                        ) => git.remote_transport(state, rid.clone(), remote.clone(), true, cx),
                        Some(PrimaryTransport::SyncDiverged { .. }) => {}
                        None => git.start_commit(state, &rid, window, cx),
                    }
                }))
        })
        .child(icon.size(px(14.0)))
        .child(div().min_w_0().truncate().child(label))
        .into_any_element()
}
