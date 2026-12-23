use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, v_flex};
use sage_workbench_store::PullRequestRecord;

use super::Peek;
use super::content::{clickable_row, muted};
use super::shown::Shown;
use crate::shell::overview_git_model::{pr_state_color, pr_state_icon, pr_state_label};
use crate::theme::SagePalette;

const MAX_PULL_REQUESTS: usize = 6;
const PULL_REQUEST_TEXT_HEIGHT: f32 = 60.0;

pub(super) fn render_pull_requests(
    shown: &Shown,
    palette: &SagePalette,
    cx: &Context<Peek>,
) -> Option<Div> {
    if shown.pull_requests.is_empty() {
        return None;
    }
    let linked = shown.pull_requests.iter().take(MAX_PULL_REQUESTS);
    Some(
        muted("Pull requests", palette).child(
            v_flex()
                .mt(px(7.0))
                .border_t_1()
                .border_color(palette.hairline)
                .children(linked.map(|linked| render_pull_request(linked, palette, cx))),
        ),
    )
}

fn render_pull_request(
    linked: &PullRequestRecord,
    palette: &SagePalette,
    cx: &Context<Peek>,
) -> impl IntoElement + use<> {
    let (state, number, url) = (linked.state, linked.number, linked.url.clone());
    let title = linked.title.as_deref().unwrap_or("Pull request");
    let state_label = pr_state_label(state);
    let branches = match (&linked.head_ref, &linked.base_ref) {
        (Some(head), Some(base)) => Some(format!("{head} → {base}")),
        (head, base) => head.as_ref().or(base.as_ref()).cloned(),
    };
    let details = [
        Some(state_label.to_owned()),
        Some(linked.repo.clone()),
        branches,
        linked.author.clone(),
    ];
    let details = details.into_iter().flatten().collect::<Vec<_>>();
    let id = SharedString::from(format!("peek-pull-request-{url}"));
    let selector = format!("peek-pull-request-{number}");
    clickable_row(id, palette)
        .debug_selector(move || selector.clone())
        .min_h(px(50.0))
        .py(px(7.0))
        .aria_label(format!(
            "Open pull request {number}, {title}, {state_label}"
        ))
        .on_click(cx.listener(move |this, _, _, cx| this.open_url(url.clone(), cx)))
        .child(
            Icon::new(pr_state_icon(state))
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(pr_state_color(state, palette)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(palette.text_primary)
                        .child(format!("#{number} {title}")),
                )
                .child(div().truncate().child(details.join(" · ")))
                .children(linked.body_preview.clone().map(|description| {
                    let selector = format!("peek-pull-request-text-{number}");
                    div()
                        .debug_selector(move || selector)
                        .max_h(px(PULL_REQUEST_TEXT_HEIGHT))
                        .overflow_hidden()
                        .text_color(palette.text_secondary)
                        .child(description)
                })),
        )
}
