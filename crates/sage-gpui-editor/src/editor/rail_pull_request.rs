//! The pull request of the open branch in the side bar. Sage only reads it.

use std::collections::HashMap;

use gpui::{AnyElement, Div, Entity, SharedString, div, prelude::*, px};
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_workbench_store::{PullRequestChecks, PullRequestRecord, PullRequestReview};

use sage_gpui_core::loading::loading_line;
use sage_gpui_core::shell_shared::overview_git_model::{forge_hint, pr_state_look};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Status, ghost_icon_button, status_mark, tinted_icon, words};

use super::diff_surface::NoteReader;
use super::rail_git_agent_marks::agent_look;
use super::rail_pull_request_files::{PullRequestFiles, pull_request_of_branch};
use super::rail_rows::{notice_text, side_bar_title};

pub(super) fn render_pull_request_view(
    state: &WorkbenchState,
    files: &Entity<PullRequestFiles>,
    palette: SagePalette,
) -> AnyElement {
    let host_id = state.active_host_id();
    let project = state.active_project.as_ref().map(|project| &*project.id);
    let found = project.map_or_else(Vec::new, |id| {
        state.runtime.branch_pull_requests(host_id, id)
    });
    let pr_roots = project.map_or_else(HashMap::new, |id| {
        state.runtime.branch_pull_request_roots(host_id, id)
    });
    let shown = pull_request_of_branch(&found, &pr_roots, state.selected_pr_url());
    let hint = project
        .and_then(|id| state.runtime.branch_forge(host_id, id))
        .and_then(|(_, forge)| forge_hint(&forge, shown.is_some(), now_millis()));
    let is_finding =
        project.is_some_and(|id| state.runtime.is_finding_branch_pull_requests(host_id, id));
    let error = project.and_then(|id| state.runtime.branch_pull_requests_error(host_id, id));
    let error = error.map(|error| {
        let reason = error.trim_end_matches('.');
        format!("Could not ask for the pull request: {reason}. Refresh to try again.")
    });
    let notice = match (project, shown) {
        (None, _) => Some("Open a folder to see its pull request.".to_owned()),
        (_, Some(record)) => hint.or(error).or_else(|| record.last_error.clone()),
        (_, None) if hint.is_some() => hint,
        (_, None) if is_finding => None,
        (_, None) => error.or_else(|| Some(no_pull_request(state))),
    };
    let button = |id: &'static str, icon, label| {
        ghost_icon_button(id, icon, label).debug_selector(move || id.to_owned())
    };
    let (refresh, compared) = (state.runtime.clone(), files.clone());
    let buttons = h_flex()
        .gap(px(4.0))
        .when(project.is_some(), |buttons| {
            buttons.child(
                button("pull-request-refresh", AssetIcon::RefreshCw, "Refresh").on_click(
                    move |_, _, cx| {
                        refresh.refresh_branch_pull_requests(host_id);
                        compared.update(cx, |files, cx| files.read_files(cx));
                    },
                ),
            )
        })
        .children(shown.map(|record| {
            let url = record.url.clone();
            button(
                "pull-request-open",
                AssetIcon::ExternalLink,
                "Open on GitHub",
            )
            .on_click(move |_, _, cx| cx.open_url(&url))
        }));
    v_flex()
        .id("pull-request-view")
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(side_bar_title("Pull Request").child(buttons))
        .children(shown.map(|record| render_details(record, project, state, palette)))
        .when(shown.is_none() && is_finding && notice.is_none(), |view| {
            let text = "Looking for the pull request…";
            view.child(loading_line("pull-request-finding", text, &palette).p_3())
        })
        .children(notice.map(|text| notice_text(text, palette.text_muted)))
        .when(shown.is_some(), |view| {
            view.child(div().flex_1().min_h_0().child(files.clone()))
        })
        .into_any_element()
}

fn no_pull_request(state: &WorkbenchState) -> String {
    let mut branches = state.repositories.roots.iter().map(|root| &root.branch);
    match branches.find_map(Option::as_ref) {
        Some(branch) => format!(
            "There is no pull request for “{branch}” yet. Ask the agent to open one, or use GitHub."
        ),
        None => "This folder has no branch with a pull request.".to_owned(),
    }
}

fn render_details(
    record: &PullRequestRecord,
    project_id: Option<&str>,
    state: &WorkbenchState,
    palette: SagePalette,
) -> Div {
    let title = record.title.as_deref().unwrap_or("Pull request");
    let (state_label, icon, color) = pr_state_look(record.state, &palette);
    let branches = match (&record.base_ref, &record.head_ref) {
        (Some(base), Some(head)) => format!("{state_label} · {base} ← {head}"),
        _ => state_label.to_owned(),
    };
    let (checks_icon, checks) = describe_checks(record.checks, palette);
    let review = match record.review {
        Some(PullRequestReview::Approved) => "Approved",
        Some(PullRequestReview::ChangesRequested) => "Changes requested",
        Some(PullRequestReview::Required) | None => "Not reviewed",
    };
    let muted = palette.text_muted;
    v_flex()
        .debug_selector(|| "pull-request-details".to_owned())
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(12.0))
        .child(
            h_flex()
                .items_start()
                .gap(px(8.0))
                .text_size(ui_px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(tinted_icon(icon, 14.0, color).mt(px(2.0)).flex_shrink_0())
                .child({
                    let num = record.number;
                    div()
                        .debug_selector(move || format!("pull-request-heading-{num}"))
                        .min_w_0()
                        .child(format!("#{} {title}", record.number))
                }),
        )
        .child(
            words(12.0, muted, branches)
                .mt(px(4.0))
                .mb(px(10.0))
                .ml(px(22.0)),
        )
        .child(detail(checks_icon, "Checks", checks, palette))
        .child(detail(
            tinted_icon(AssetIcon::MessageSquare, 14.0, muted).flex_shrink_0(),
            "Review",
            review.into(),
            palette,
        ))
        .children(written_by(record, project_id, state).map(|author| {
            let icon = tinted_icon(AssetIcon::Bot, 14.0, muted).flex_shrink_0();
            detail(icon, "Written by", author, palette)
        }))
}

fn detail(
    mark: impl IntoElement,
    name: &'static str,
    value: SharedString,
    palette: SagePalette,
) -> Div {
    h_flex()
        .h(px(26.0))
        .gap(px(8.0))
        .text_size(ui_px(12.0))
        .child(mark)
        .child(
            div()
                .flex_1()
                .flex_shrink_0()
                .text_color(palette.text_secondary)
                .child(name),
        )
        .child(div().min_w_0().truncate().child(value))
}

fn describe_checks(
    checks: Option<PullRequestChecks>,
    palette: SagePalette,
) -> (AnyElement, SharedString) {
    let Some(checks) = checks else {
        let icon = tinted_icon(AssetIcon::CircleCheck, 14.0, palette.text_muted);
        return (icon.into_any_element(), "No checks".into());
    };
    let counts = [
        (checks.failed, "failed"),
        (checks.running, "running"),
        (checks.passed, "passed"),
    ];
    let counts = counts.into_iter().filter(|(count, _)| *count > 0);
    let text = counts.map(|(count, what)| format!("{count} {what}"));
    let text = text.collect::<Vec<_>>().join(", ");
    let status = if checks.failed > 0 {
        Status::Failed
    } else if checks.running > 0 {
        Status::Running
    } else {
        Status::Done
    };
    let mark = status_mark(status, &palette);
    (mark, text.into())
}

fn written_by(
    record: &PullRequestRecord,
    project_id: Option<&str>,
    state: &WorkbenchState,
) -> Option<SharedString> {
    let agent = thread_that_wrote(record, project_id, state).map(|reader| reader.agent);
    agent.or_else(|| record.author.clone().map(Into::into))
}

fn thread_that_wrote(
    record: &PullRequestRecord,
    project_id: Option<&str>,
    state: &WorkbenchState,
) -> Option<NoteReader> {
    let names_it = |chat_id: &String| {
        let linked = state.chat_pull_requests.get(chat_id);
        linked.is_some_and(|records| records.iter().any(|it| it.url == record.url))
    };
    let is_elsewhere = |project: &str| Some(project) != project_id;
    let rows = state.thread_list().rows().iter();
    let row = rows
        .filter(|row| row.chat_ids.iter().any(names_it))
        .min_by_key(|row| is_elsewhere(&row.thread.project_id))?;
    let thread = &row.thread;
    let side_chats = row.side_chats.iter().map(|side| &side.chat_id);
    let mut chats = std::iter::once(&thread.thread_id).chain(side_chats);
    let chat_id = chats.find(|it| names_it(it)).unwrap_or(&thread.thread_id);
    let (mark, agent) = agent_look(thread.binding_id.as_deref()?, state);
    Some(NoteReader {
        project_id: thread.project_id.clone(),
        chat_id: chat_id.clone(),
        title: state.shown_chat_title(chat_id),
        elsewhere: is_elsewhere(&thread.project_id).then(|| {
            let name = thread.project_name.as_ref();
            name.map_or_else(
                || " outside this project".to_owned(),
                |name| format!(" in project {name}"),
            )
        }),
        agent,
        mark,
    })
}

pub(super) fn thread_of_pull_request(
    state: &WorkbenchState,
    project_id: &str,
    number: u64,
    branch: &str,
) -> Option<NoteReader> {
    let of_open_branch = state
        .runtime
        .branch_pull_requests(state.active_host_id(), project_id);
    let rows = state.thread_list().rows().iter();
    let here = rows.filter(|row| row.thread.project_id == project_id);
    let known = here.flat_map(|row| state.thread_pull_requests(&row.chat_ids));
    let mut records = of_open_branch.iter().chain(known);
    let record = records
        .find(|record| record.number == number && record.head_ref.as_deref() == Some(branch))?;
    thread_that_wrote(record, Some(project_id), state)
}
