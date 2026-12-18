//! Persistent `EditorReviewBar` displayed above the Editor tab strip when
//! reviewing files from an Agent chat (`sage-ui-refresh` cohesive styling).

use gpui::{AnyElement, App, Entity, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewIntent, EditorReviewScope, EditorReviewSession,
    MAX_EDITOR_REVIEW_FILES,
};

use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

pub(super) fn render_review_bar(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &App,
) -> Option<AnyElement> {
    let st = state.read(cx);
    let session = st.editor_review.session.as_ref()?;
    let files = scope_resources(st, session);
    let total = files.len();
    let idx = session
        .active_path
        .as_deref()
        .and_then(|p| files.iter().position(|r| r.relative_path == p))
        .unwrap_or(0);
    let counter = if total == 0 {
        "0 / 0".to_owned()
    } else {
        format!("{} / {total}", idx + 1)
    };
    let (active_scope, active_mode) = (session.scope, session.popover_mode);

    let scope_btns = [
        (EditorReviewScope::ThisTurn, "This turn"),
        (EditorReviewScope::ThisChat, "This chat"),
        (EditorReviewScope::AllGit, "All Git"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (scope, label))| {
        let s = state.clone();
        let b = Button::new(("rev-scope", i))
            .xsmall()
            .label(label)
            .on_click(move |_, _, cx| {
                s.update(cx, |st, cx| {
                    st.dispatch_review_intent(EditorReviewIntent::SetScope { scope }, cx)
                });
            });
        if scope == active_scope {
            b.secondary()
        } else {
            b.ghost()
        }
    });

    let mode_btns = [
        (EditorChatPopoverMode::Floating, "Float"),
        (EditorChatPopoverMode::Docked, "Dock"),
        (EditorChatPopoverMode::Pill, "Pill"),
        (EditorChatPopoverMode::Closed, "Hide"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (mode, label))| {
        let s = state.clone();
        let b = Button::new(("rev-mode", i))
            .xsmall()
            .label(label)
            .on_click(move |_, _, cx| {
                s.update(cx, |st, cx| {
                    st.dispatch_review_intent(
                        EditorReviewIntent::SetPopoverMode { popover_mode: mode },
                        cx,
                    )
                });
            });
        if mode == active_mode {
            b.secondary()
        } else {
            b.ghost()
        }
    });

    let prev_res = (total > 1).then(|| files[(idx + total - 1) % total].clone());
    let next_res = (total > 1).then(|| files[(idx + 1) % total].clone());
    let (st_prev, st_next, st_done) = (state.clone(), state.clone(), state.clone());

    Some(
        h_flex()
            .h(px(36.0))
            .w_full()
            .px_3()
            .flex_shrink_0()
            .justify_between()
            .gap_2()
            .bg(palette.accent_surface)
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Icon::new(IconName::Bot)
                            .xsmall()
                            .text_color(palette.accent_text),
                    )
                    .children(scope_btns),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("rev-prev")
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronLeft)
                            .labeled("Previous file")
                            .disabled(prev_res.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(res) = prev_res.clone() {
                                    step_to_review_file(&st_prev, res, cx);
                                }
                            }),
                    )
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(palette.text_primary)
                            .child(counter),
                    )
                    .child(
                        Button::new("rev-next")
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronRight)
                            .labeled("Next file")
                            .disabled(next_res.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(res) = next_res.clone() {
                                    step_to_review_file(&st_next, res, cx);
                                }
                            }),
                    ),
            )
            .child(
                h_flex().gap_1().children(mode_btns).child(
                    Button::new("rev-done")
                        .xsmall()
                        .primary()
                        .label("Done")
                        .on_click(move |_, _, cx| {
                            st_done.update(cx, |st, cx| {
                                st.dispatch_review_intent(EditorReviewIntent::Clear, cx)
                            });
                        }),
                ),
            )
            .into_any_element(),
    )
}

pub(super) fn scope_resources(
    st: &WorkbenchState,
    session: &EditorReviewSession,
) -> Vec<ResourceRef> {
    match session.scope {
        EditorReviewScope::ThisTurn => session.files.iter().map(|f| f.resource.clone()).collect(),
        EditorReviewScope::ThisChat => session
            .chat_files
            .as_deref()
            .unwrap_or(&session.files)
            .iter()
            .map(|f| f.resource.clone())
            .collect(),
        EditorReviewScope::AllGit => st
            .repositories
            .roots
            .iter()
            .flat_map(|r| r.changes.iter().map(|c| c.resource.clone()))
            .take(MAX_EDITOR_REVIEW_FILES)
            .collect(),
    }
}

fn step_to_review_file(state: &Entity<WorkbenchState>, resource: ResourceRef, cx: &mut App) {
    state.update(cx, |st, cx| {
        st.dispatch_review_intent(
            EditorReviewIntent::SetActivePath {
                active_path: Some(resource.relative_path.clone()),
            },
            cx,
        );
        st.open_diff_tab(resource, cx);
    });
}
