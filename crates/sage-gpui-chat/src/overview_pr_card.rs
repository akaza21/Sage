//! Associated PR row and rich `Tooltip::element` PR hover card for Overview.

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::{text::counted, time::now_millis};
use sage_workbench_store::{
    PullRequestChecks, PullRequestMergeable, PullRequestRecord, PullRequestReview,
};

use super::overview_parts::{link_row, row_label};
use crate::agent::format_relative_age;
use sage_gpui_core::shell_shared::overview_git_model::{
    OverviewPrLine, OverviewRepoLine, pr_state_look,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    Status, change_counts, marked_icon_button, picks, status_mark, tinted_icon, words,
};

struct RepoCard(OverviewRepoLine, SagePalette);

impl Render for RepoCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (repo, p) = (&self.0, self.1);
        let ab = (repo.ahead > 0 || repo.behind > 0)
            .then(|| format!("↑{} ↓{}", repo.ahead, repo.behind));
        let branch_line = match (repo.upstream.as_deref(), ab.as_deref()) {
            (Some(u), Some(a)) => format!("{} · {u} ({a})", repo.branch),
            (Some(u), None) => format!("{} · {u}", repo.branch),
            (None, Some(a)) => format!("{} ({a})", repo.branch),
            (None, None) => repo.branch.clone(),
        };
        let hint = match (repo.changed_count > 0, repo.is_child_repo) {
            (true, true) => "Click to view changed files",
            (true, false) => "Click to view changed files · Open in Editor",
            (false, true) => "Child repository · open folder directly for Source Control",
            (false, false) => "Click to open Source Control in Editor",
        };
        let files = repo
            .dirty_label
            .clone()
            .unwrap_or_else(|| repo.changed_count.to_string());
        v_flex()
            .debug_selector(|| "ov-repo-hover-card".into())
            .w(px(268.0))
            .py(px(4.0))
            .gap(px(4.0))
            .children(repo.folder.as_ref().map(|f| {
                words(12.0, p.text_primary, f.clone())
                    .w_full()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
            }))
            .child(card_asset_row(
                AssetIcon::GitBranch,
                p.accent_text,
                branch_line,
                p.text_secondary,
            ))
            .when(repo.changed_count > 0 || repo.dirty_label.is_some(), |c| {
                c.child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(words(11.5, p.text_muted, format!("{files} changed")))
                        .when(repo.has_line_stats, |r| {
                            r.child(
                                change_counts(repo.additions, repo.deletions, &p)
                                    .text_size(ui_px(11.5)),
                            )
                            .when(repo.counts_partial, |r| {
                                r.child(words(10.5, p.text_dim, "(partial)"))
                            })
                        }),
                )
            })
            .child(words(10.5, p.text_dim, hint))
    }
}

pub(super) fn build_repo_tooltip(
    repo: OverviewRepoLine,
    p: SagePalette,
    w: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = cx.new(|_| RepoCard(repo, p));
    Tooltip::element(move |_, _| view.clone()).build(w, cx)
}

struct PrCard(PullRequestRecord, SagePalette);

pub(super) fn card_asset_row(i: AssetIcon, ic: Hsla, t: impl Into<SharedString>, tc: Hsla) -> Div {
    let icon = tinted_icon(i, 12.5, ic).flex_shrink_0().into_any_element();
    icon_row(icon, t.into(), tc)
}

fn icon_row(icon: AnyElement, text: SharedString, color: Hsla) -> Div {
    let label = words(11.5, color, text).flex_1().min_w_0().truncate();
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .child(icon)
        .child(label)
}

fn check_status(c: PullRequestChecks, p: &SagePalette) -> (Status, Hsla) {
    match (c.failed > 0, c.running > 0) {
        (true, _) => (Status::Failed, p.danger),
        (false, true) => (Status::Running, p.warning),
        (false, false) => (Status::Done, p.success),
    }
}

impl Render for PrCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (pr, p) = (&self.0, self.1);
        let (state_label, state_icon, state_color) = pr_state_look(pr.state, &p);
        let title = pr
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or("Pull request");
        let age = format_relative_age(pr.updated_at_ms, now_millis());
        let mut meta = vec![state_label.to_owned()];
        if let Some(a) = pr.author.as_deref().filter(|a| !a.is_empty()) {
            meta.push(format!("@{a}"));
        }
        if !age.is_empty() {
            meta.push(age);
        }
        let heading = words(12.5, p.text_primary, title.to_owned())
            .w_full()
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .line_clamp(2)
            .text_ellipsis();
        let slug = words(11.0, p.text_muted, format!("#{} · {}", pr.number, pr.repo))
            .w_full()
            .min_w_0()
            .truncate();
        let mut card = v_flex()
            .debug_selector(|| "ov-pr-hover-card".into())
            .w(px(284.0))
            .py(px(4.0))
            .gap(px(5.0))
            .child(heading)
            .child(slug)
            .child(card_asset_row(
                state_icon,
                state_color,
                meta.join(" · "),
                p.text_secondary,
            ));
        if let Some((b, h)) = pr.base_ref.as_deref().zip(pr.head_ref.as_deref()) {
            card = card.child(card_asset_row(
                AssetIcon::GitBranch,
                p.text_muted,
                format!("{b} ← {h}"),
                p.text_muted,
            ));
        }
        if let Some(c) = pr.checks {
            let (st, _) = check_status(c, &p);
            let parts = [
                (c.failed, "failed"),
                (c.running, "running"),
                (c.passed, "passed"),
            ];
            let txt: Vec<_> = parts
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, l)| format!("{n} {l}"))
                .collect();
            card = card.child(icon_row(
                status_mark(st, &p),
                txt.join(", ").into(),
                p.text_secondary,
            ));
        }
        if let Some(r) = pr.review {
            let (l, c) = match r {
                PullRequestReview::Approved => ("Approved", p.success),
                PullRequestReview::ChangesRequested => ("Changes requested", p.danger),
                PullRequestReview::Required => ("Review required", p.warning),
            };
            card = card.child(card_asset_row(AssetIcon::MessageSquare, c, l, c));
        }
        if pr.changed_files.is_some() || pr.additions.is_some() || pr.deletions.is_some() {
            let files = pr
                .changed_files
                .map(|n| words(11.5, p.text_secondary, counted(n as usize, "file")));
            let diff = (pr.additions.is_some() || pr.deletions.is_some()).then(|| {
                change_counts(pr.additions.unwrap_or(0), pr.deletions.unwrap_or(0), &p)
                    .text_size(ui_px(11.5))
            });
            let row = h_flex()
                .gap(px(6.0))
                .items_center()
                .child(tinted_icon(AssetIcon::FileDiff, 12.5, p.text_muted).flex_shrink_0());
            card = card.child(row.children(files).children(diff));
        }
        if pr.mergeable == Some(PullRequestMergeable::Conflicting) {
            card = card.child(card_asset_row(
                AssetIcon::CircleAlert,
                p.danger,
                "Merge conflicts",
                p.danger,
            ));
        }
        if let Some(body) = pr.body_preview.as_deref().filter(|b| !b.is_empty()) {
            let clean = body.split_whitespace().collect::<Vec<_>>().join(" ");
            if !clean.is_empty() {
                card = card.child(
                    words(11.0, p.text_muted, clean)
                        .w_full()
                        .min_w_0()
                        .line_clamp(2)
                        .text_ellipsis(),
                );
            }
        }
        card.child(words(10.5, p.text_dim, "Click to open on GitHub"))
    }
}

pub(super) fn render_pull_request(
    state: &Entity<WorkbenchState>,
    idx: usize,
    item: &OverviewPrLine,
    p: SagePalette,
) -> impl IntoElement + use<> {
    let pr = &item.record;
    let (url, num, card_pr) = (pr.url.clone(), pr.number, pr.clone());
    let (state_label, icon, color) = pr_state_look(pr.state, &p);
    let shown = pr.title.clone().unwrap_or_else(|| pr.repo.clone());
    let group: SharedString = format!("ov-pr-g-{idx}").into();
    let dot = pr.checks.map(|c| {
        div()
            .size(px(6.0))
            .rounded_full()
            .bg(check_status(c, &p).1)
            .flex_shrink_0()
    });
    let files_btn = item.can_view_files.then(|| {
        let pr_url = pr.url.clone();
        marked_icon_button(
            format!("ov-pr-files-{idx}"),
            tinted_icon(AssetIcon::FileDiff, 11.5, p.text_muted),
            "View PR files in Editor",
        )
        .size(px(18.0))
        .rounded(px(4.0))
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .hover(move |s| s.bg(p.row_selected))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(picks(state, move |s, _, cx| {
            cx.stop_propagation();
            s.open_pull_request_in_editor_from_chat(pr_url.clone(), cx);
        }))
    });
    let ext = div()
        .flex_shrink_0()
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .child(tinted_icon(AssetIcon::ExternalLink, 11.0, p.text_dim));
    let badge = div()
        .debug_selector(move || format!("ov-pr-icon-{idx}"))
        .flex_shrink_0()
        .child(tinted_icon(icon, 13.0, color));
    let repo_tag = item.repo_label.as_ref().map(|label| {
        let sel = format!("ov-pr-repo-{idx}-{label}");
        words(11.0, p.text_muted, label.clone())
            .debug_selector(move || sel)
            .max_w(px(76.0))
            .flex_shrink_0()
            .truncate()
    });
    let title = row_label(shown.clone(), p)
        .debug_selector(move || format!("ov-pr-title-{idx}"))
        .text_size(ui_px(11.5));
    let aria = match item.repo_label.as_deref() {
        Some(label) => format!("PR #{num} · {label} · {shown} · {state_label}"),
        None => format!("PR #{num} · {shown} · {state_label}"),
    };
    link_row(format!("ov-pr-{idx}"), aria, 24.0, p)
        .group(group)
        .px(px(4.0))
        .gap(px(5.0))
        .tooltip(move |w, cx| {
            let v = cx.new(|_| PrCard(card_pr.clone(), p));
            Tooltip::element(move |_, _| v.clone()).build(w, cx)
        })
        .on_click(move |_, _, cx| {
            if url.starts_with("https://") {
                cx.open_url(&url);
            }
        })
        .child(badge)
        .children(repo_tag)
        .child(
            words(12.0, p.text_primary, format!("#{num}"))
                .font_weight(FontWeight::MEDIUM)
                .flex_shrink_0(),
        )
        .child(title)
        .children(dot)
        .children(files_btn)
        .child(ext)
}
