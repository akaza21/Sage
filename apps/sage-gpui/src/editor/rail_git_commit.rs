//! Message box, Commit button with its menu, and the bar of a merge or rebase.

use gpui::{
    AnyElement, App, AppContext as _, Context, Focusable as _, FontWeight, Role, SharedString,
    Window, div, point, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;

use crate::popover::bounds_tracker;
use crate::theme::SagePalette;
use crate::ui::{ContextMenu, ContextMenuItem, Labeled as _, first_click};

use super::git_rules::{
    ExclusiveSequence, PrimaryTransport, Transport, can_change_last_commit, can_start_commit,
    current_local_branch, exclusive_sequence, has_conflicts, has_staged_changes,
    primary_transport_action, push_remote,
};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::GitRailState;
use super::rail_git_questions::{Question, render_question};

pub(super) const COMMIT_MENU: &str = "scm-commit-menu";
const COMMIT_MENU_WIDTH: f32 = 220.0;

impl EditorRail {
    pub(super) fn follow_merges(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, runtime)) = project_and_runtime(&self.state, cx) else {
            return;
        };
        let roots = &self.state.read(cx).repositories.roots;
        let roots = roots
            .iter()
            .map(|root| (root.root_id.clone(), root.merge_in_progress));
        for (root_id, is_merging) in roots.collect::<Vec<_>>() {
            let offered = self.git.merge_messages.get(&root_id).cloned();
            if !is_merging {
                self.git.merge_messages.remove(&root_id);
                let typed = self.state.read(cx).commit_message(&root_id);
                if !typed.is_empty() && offered == Some(typed) {
                    self.set_commit_message(&root_id, String::new(), cx);
                }
            }
            if !is_merging || offered.is_some() {
                continue;
            }
            self.git
                .merge_messages
                .insert(root_id.clone(), String::new());
            let (runtime, project_id, root) =
                (runtime.clone(), project_id.clone(), root_id.clone());
            let read =
                cx.background_spawn(async move { runtime.git_merge_message(&project_id, &root) });
            cx.spawn(async move |rail, cx| {
                let Ok(message) = read.await else { return };
                let _ = rail.update(cx, |rail, cx| {
                    let is_merging = rail.git.merge_messages.contains_key(&root_id);
                    let typed = rail.state.read(cx).commit_message(&root_id);
                    if is_merging && (typed.is_empty() || typed == message) {
                        rail.set_commit_message(&root_id, message.clone(), cx);
                        rail.git.merge_messages.insert(root_id, message);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

pub(super) fn render_commit(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    window: &mut Window,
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
                                    .on_click(first_click(cx.listener(move |this, _, _, cx| {
                                        this.git.continue_sequence(
                                            &this.state,
                                            rid_cont.clone(),
                                            active_seq,
                                            cx,
                                        );
                                    }))),
                            )
                        })
                        .child(
                            Button::new(("scm-seq-abort", root_idx))
                                .xsmall()
                                .danger()
                                .disabled(git.busy)
                                .label(format!("Abort {}", active_seq.label()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let question = Question::Abort(active_seq);
                                    this.git.ask(rid_abort.clone(), question, cx);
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
    box_el = box_el.child(render_main_button(git, root_idx, root, p, window, cx));

    box_el
        .children(
            git.question
                .as_ref()
                .filter(|(_, question)| !question.is_about_repository())
                .and_then(|_| render_question(git, root, p, cx)),
        )
        .into_any_element()
}

fn render_main_button(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    window: &mut Window,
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
    let ready = possible && !git.busy;
    let menu_open = git.commit_menu_root.as_ref() == Some(&rid);
    let (action_root, menu_root) = (rid.clone(), rid);
    let half = |id: &'static str| {
        h_flex()
            .id((id, root_idx))
            .debug_selector(move || id.to_owned())
            .h(px(26.0))
            .justify_center()
            .bg(p.text_primary)
            .text_color(p.card)
            .border_1()
            .border_color(p.text_primary)
    };
    let action = half("scm-commit")
        .role(Role::Button)
        .aria_label(label.clone())
        .flex_1()
        .min_w_0()
        .gap(px(6.0))
        .rounded_l(px(4.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .when(!ready, |button| button.opacity(0.4))
        .when(ready, |button| {
            button
                .tab_index(0)
                .focus_visible(move |button| button.border_color(p.accent))
                .cursor_pointer()
                .hover(|button| button.opacity(0.92))
                .on_click(first_click(cx.listener(move |rail, _, window, cx| {
                    let (git, state, root_id) = (&mut rail.git, &rail.state, action_root.clone());
                    match &transport {
                        Some(PrimaryTransport::Pull { .. }) => git.pull_root(state, root_id, cx),
                        Some(
                            PrimaryTransport::Push { remote, .. }
                            | PrimaryTransport::Publish { remote },
                        ) => {
                            let remote = remote.clone();
                            git.remote_transport(state, root_id, remote, Transport::Push, cx);
                        }
                        Some(PrimaryTransport::SyncDiverged { .. }) => {}
                        None => git.start_commit(state, &root_id, None, window, cx),
                    }
                })))
        })
        .child(icon.size(px(14.0)))
        .child(div().min_w_0().truncate().child(label));
    let caret = half("scm-commit-menu-button")
        .labeled("More Commit Actions")
        .w(px(26.0))
        .flex_shrink_0()
        .rounded_r(px(4.0))
        .tab_index(0)
        .focus_visible(move |button| button.border_color(p.accent))
        .cursor_pointer()
        .hover(|button| button.opacity(0.92))
        .on_click(cx.listener(move |rail, _, window, cx| {
            rail.git.toggle_commit_menu(menu_root.clone(), window, cx);
        }))
        .child(Icon::new(IconName::ChevronDown).size(px(14.0)));
    h_flex()
        .relative()
        .mb(px(2.0))
        .gap(px(1.0))
        .children(
            git.commit_boxes
                .get(&root.root_id)
                .map(|commit_box| bounds_tracker(commit_box.button_bounds.clone())),
        )
        .child(action)
        .child(caret)
        .when(menu_open, |row| {
            row.children(render_commit_menu(git, root, p, window, cx))
        })
        .into_any_element()
}

fn render_commit_menu(
    git: &GitRailState,
    root: &RootRepositoryStatus,
    p: SagePalette,
    window: &mut Window,
    cx: &mut Context<EditorRail>,
) -> Option<AnyElement> {
    let host_bounds = &git.commit_boxes.get(&root.root_id)?.button_bounds;
    let bounds = host_bounds.get()?;
    let commit = |id, label, then: Option<Transport>| {
        let (rail, root_id) = (cx.entity(), root.root_id.clone());
        ContextMenuItem::new(id, label, move |window, cx| {
            rail.update(cx, |rail, cx| {
                rail.git
                    .start_commit(&rail.state, &root_id, then, window, cx);
            });
        })
    };
    let can_commit = !git.busy && can_start_commit(root);
    let can_send = can_commit && push_remote(root).is_some();
    let can_amend = !git.busy
        && can_change_last_commit(root)
        && (has_staged_changes(root) || !git.message(&root.root_id, cx).is_empty());
    let (rail, amend_root) = (cx.entity(), root.root_id.clone());
    let last = root.recent_commits.first().cloned();
    let amend = ContextMenuItem::new("scm-c-amend", "Commit (Amend)", move |_, cx| {
        rail.update(cx, |rail, cx| {
            if let Some(last) = last.clone() {
                rail.git.ask(amend_root.clone(), Question::Amend(last), cx);
            }
        });
    });
    let groups = vec![
        vec![
            commit("scm-c-commit", "Commit", None)
                .keys(crate::platform::label("Cmd+Enter", "Ctrl+Enter"))
                .only_if(can_commit),
            amend.only_if(can_amend),
        ],
        vec![
            commit("scm-c-push", "Commit & Push", Some(Transport::Push)).only_if(can_send),
            commit("scm-c-sync", "Commit & Sync", Some(Transport::Sync)).only_if(can_send),
        ],
    ];
    let menu = ContextMenu {
        id: COMMIT_MENU,
        width: COMMIT_MENU_WIDTH,
        groups,
        at: point(bounds.right() - px(COMMIT_MENU_WIDTH), bounds.bottom()).into(),
        host_bounds,
    };
    let rail = cx.entity();
    let close = move |cx: &mut App| {
        rail.update(cx, |rail, cx| {
            if rail.git.commit_menu_root.take().is_some() {
                cx.notify();
            }
        });
    };
    Some(menu.render(p, window, close, cx))
}

pub(super) fn message_placeholder(branch: Option<&str>) -> String {
    let keys = crate::platform::label("Cmd+Enter", "Ctrl+Enter");
    match current_local_branch(branch) {
        Some(branch) => format!("Message ({keys} to commit on “{branch}”)"),
        None => format!("Message ({keys} to commit)"),
    }
}
