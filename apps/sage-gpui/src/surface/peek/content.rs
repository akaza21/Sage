use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, canvas, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::TextView;
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::FileChange;
use sage_workbench_store::PullRequestRecord;

use super::Peek;
use super::answers::Reading;
use super::shown::{SentAnswer, Shown};
use crate::file_icons::render_file_icon;
use crate::loading::render_load_error_box;
use crate::requests::{choice_row, is_cut, request_text, tick};
use crate::shell::overview_git_model::{pr_state_color, pr_state_icon, pr_state_label};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{status_label, text_button};

const MAX_FILES: usize = 6;
const MAX_PULL_REQUESTS: usize = 6;
const CLOSED_TEXT_HEIGHT: f32 = 200.0;

impl Peek {
    pub(super) fn render_question(
        &self,
        shown: &Shown,
        reading: &Reading,
        opened_height: f32,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let sent = shown.sent.as_ref();
        let card = match &shown.request {
            Some((_, card)) => card,
            None => &sent?.card,
        };
        let choices = shown.request.iter().flat_map(|(_, card)| {
            let offered = reading.offered(card).enumerate();
            offered.map(|(index, choice)| {
                let primary = index == 0 && card.suggests_first && choice.is_some();
                let picked = self.picked.as_ref().is_some_and(|(row, _)| *row == index);
                let (label, detail) =
                    choice.map_or(("Show all", ""), |choice| (&choice.label, &choice.detail));
                choice_row(
                    "peek-choice",
                    index,
                    label,
                    detail,
                    primary,
                    picked,
                    palette,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
            })
        });
        let height = if reading.shows_all {
            opened_height
        } else {
            opened_height.min(CLOSED_TEXT_HEIGHT)
        };
        let (cut, measured, peek) = (
            is_cut(&reading.question),
            reading.question.clone(),
            cx.entity_id(),
        );
        Some(
            v_flex()
                .flex_shrink_0()
                .mt(px(12.0))
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("peek-question")
                                .max_h(px(height))
                                .overflow_y_scroll()
                                .track_scroll(&reading.question)
                                .pr(px(10.0))
                                .child(request_text(card, 18.0, palette)),
                        )
                        .child(
                            canvas(
                                move |_, window, cx| {
                                    if is_cut(&measured) != cut {
                                        window.defer(cx, move |_, cx| cx.notify(peek));
                                    }
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .size_0(),
                        )
                        .when(cut, |text| {
                            text.child(Scrollbar::vertical(&reading.question))
                        }),
                )
                .child(
                    v_flex()
                        .mt(px(12.0))
                        .gap(px(6.0))
                        .children(choices)
                        .children(sent.map(|sent| render_sent(sent, palette, cx))),
                ),
        )
    }

    pub(super) fn render_result(
        &self,
        shown: &Shown,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let Some(summary) = &shown.summary else {
            let Some(error) = &shown.error else {
                return Some(muted("Loading…", palette).into_any_element());
            };
            let (peek, message) = (
                cx.weak_entity(),
                format!("Couldn't load this thread: {error}"),
            );
            let retry = render_load_error_box(
                "peek-error",
                message,
                *palette,
                Some(Box::new(move |cx| {
                    let _ = peek.update(cx, |peek, cx| peek.load(cx));
                })),
            );
            return Some(div().mt(px(20.0)).child(retry).into_any_element());
        };
        let Some(result) = &summary.result else {
            let text = "No result yet.";
            return (shown.request.is_none() && shown.sent.is_none())
                .then(|| muted(text, palette).into_any_element());
        };
        let id = SharedString::from(format!("peek-result-{}", self.seq));
        Some(
            muted("Latest result", palette)
                .child(
                    div()
                        .mt(px(7.0))
                        .text_size(px(13.5))
                        .line_height(px(21.0))
                        .text_color(if result.failed {
                            palette.danger
                        } else {
                            palette.text_primary
                        })
                        .child(TextView::markdown(id, result.text.clone())),
                )
                .into_any_element(),
        )
    }
}

fn muted(text: &'static str, palette: &SagePalette) -> Div {
    v_flex()
        .flex_shrink_0()
        .mt(px(20.0))
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .child(div().font_medium().child(text))
}

pub(super) fn render_place(shown: &Shown, palette: &SagePalette) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(px(6.0))
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .map(|row| match shown.status {
            Some(status) => row.child(status_label("peek-status", status, palette)),
            None => row.child("Not started"),
        })
        .child(div().min_w_0().truncate().child(shown.place.clone()))
        .children(shown.branch.clone().map(|branch| {
            h_flex()
                .debug_selector(|| "peek-branch".to_owned())
                .min_w_0()
                .gap(px(4.0))
                .child("·")
                .child(
                    Icon::new(AssetIcon::GitBranch)
                        .size(px(12.0))
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(branch))
        }))
        .child(div().flex_1())
        .children(
            shown
                .mark
                .as_ref()
                .map(|mark| harness_mark(mark, 14.0, palette)),
        )
}

fn render_sent(sent: &SentAnswer, palette: &SagePalette, cx: &Context<Peek>) -> Div {
    h_flex()
        .h(px(34.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .gap(px(9.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.hairline)
        .text_size(px(13.0))
        .text_color(palette.text_secondary)
        .child(tick(false, palette))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_medium()
                .text_color(palette.text_primary)
                .child(sent.answer.clone()),
        )
        .child("sent")
        .child(div().flex_1())
        .child(
            text_button("peek-undo", "Undo", palette)
                .debug_selector(|| "peek-undo".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))),
        )
}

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
        .h(px(50.0))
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
                        .truncate()
                        .text_size(px(13.0))
                        .text_color(palette.text_primary)
                        .child(format!("#{number} {title}")),
                )
                .child(div().truncate().child(details.join(" · "))),
        )
}

fn clickable_row(id: SharedString, palette: &SagePalette) -> Stateful<Div> {
    let (hover, accent) = (palette.row_hover, palette.accent);
    h_flex()
        .id(id)
        .gap(px(9.0))
        .border_b_1()
        .border_color(palette.hairline)
        .cursor_pointer()
        .hover(move |row| row.bg(hover))
        .tab_index(0)
        .focus_visible(move |row| row.border_color(accent))
        .role(Role::Button)
}

pub(super) fn render_files(
    shown: &Shown,
    palette: &SagePalette,
    cx: &Context<Peek>,
) -> Option<Div> {
    let summary = shown.summary.as_ref()?;
    if summary.changed_files.is_empty() {
        return None;
    }
    let files = summary.changed_files.iter().take(MAX_FILES);
    let more = summary.changed_file_count.saturating_sub(MAX_FILES);
    Some(
        muted("Changed files", palette).child(
            v_flex()
                .mt(px(7.0))
                .border_t_1()
                .border_color(palette.hairline)
                .children(files.map(|file| render_file(file, palette, cx)))
                .when(more > 0, |list| {
                    list.child(
                        div()
                            .pt(px(7.0))
                            .child(format!("{more} more in the full chat")),
                    )
                }),
        ),
    )
}

fn render_file(
    file: &FileChange,
    palette: &SagePalette,
    cx: &Context<Peek>,
) -> impl IntoElement + use<> {
    let path = file.resource.relative_path.as_str();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let resource = file.resource.clone();
    let selector = format!("peek-file-{path}");
    let count = |sign: char, lines: Option<u64>, color| {
        lines.map(|lines| {
            div()
                .flex_shrink_0()
                .text_color(color)
                .child(format!("{sign}{lines}"))
        })
    };
    clickable_row(selector.clone().into(), palette)
        .debug_selector(move || selector.clone())
        .h(px(34.0))
        .aria_label(format!("Open changes in {path}"))
        .on_click(cx.listener(move |this, _, _, cx| this.open_file(resource.clone(), cx)))
        .child(render_file_icon(path, 14.0, palette))
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(280.0))
                .truncate()
                .text_size(px(13.0))
                .text_color(palette.text_primary)
                .child(name.to_owned()),
        )
        .child(div().flex_1().min_w_0().truncate().child(folder.to_owned()))
        .children(count('+', file.additions, palette.success))
        .children(count('−', file.deletions, palette.danger))
}

pub(super) fn render_open_button(
    palette: &SagePalette,
    cx: &Context<Peek>,
) -> impl IntoElement + use<> {
    let (hover, accent) = (palette.fill_soft, palette.accent);
    h_flex()
        .id("peek-open-chat")
        .debug_selector(|| "peek-open-chat".to_owned())
        .flex_shrink_0()
        .self_start()
        .mt(px(18.0))
        .h(px(32.0))
        .px(px(13.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .bg(palette.row_selected)
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .tab_index(0)
        .focus_visible(move |button| button.border_color(accent))
        .role(Role::Button)
        .aria_label("Open the full chat in Agent")
        .text_size(px(13.0))
        .font_medium()
        .text_color(palette.text_primary)
        .on_click(cx.listener(|this, _, _, cx| {
            this.open_chat(cx);
        }))
        .child("Open the full chat in Agent")
        .child(Icon::new(AssetIcon::ArrowUpRight).size(px(13.0)))
}
