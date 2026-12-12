//! Inline composer popovers triggered from the textarea (`/` commands and `@` file mentions).

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_core::AvailableCommand;
use sage_domain::project::WorkspaceEntry;

use super::ComposerView;
use super::popovers::{popover_shell, section_head};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlashAction {
    Clear,
    Plan,
    Review,
    Files,
    New,
}

const SLASH_COMMANDS: [(&str, &str, IconName, SlashAction); 5] = [
    (
        "/clear",
        "Clear draft, context chips, and attachments",
        IconName::Close,
        SlashAction::Clear,
    ),
    (
        "/plan",
        "Toggle Plan mode for this turn",
        IconName::FileText,
        SlashAction::Plan,
    ),
    (
        "/review",
        "Open workspace changes in right pane",
        IconName::Eye,
        SlashAction::Review,
    ),
    (
        "/files",
        "Open Quick Open file switcher",
        IconName::Search,
        SlashAction::Files,
    ),
    (
        "/new",
        "Start a new chat in this project",
        IconName::Plus,
        SlashAction::New,
    ),
];

pub(super) fn render_slash_popover(
    query: &str,
    acp_commands: &[AvailableCommand],
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let needle = query.trim().to_lowercase();
    let trimmed = needle.trim_start_matches('/');
    let hover = palette.row_hover;
    let mut scroll = v_flex()
        .id(SharedString::from(format!("slash-scroll-{slot_tag}")))
        .max_h(px(260.0))
        .overflow_y_scrollbar();
    let mut matched = 0usize;

    let mut acp_rows: Vec<&AvailableCommand> = acp_commands
        .iter()
        .filter(|c| {
            trimmed.is_empty()
                || c.name.to_lowercase().contains(trimmed)
                || c.description.to_lowercase().contains(trimmed)
        })
        .take(24)
        .collect();
    acp_rows.sort_by_key(|c| c.name.as_str());

    if !acp_rows.is_empty() {
        scroll = scroll.child(section_head("Session commands & skills", palette));
        for (idx, cmd) in acp_rows.into_iter().enumerate() {
            let comp = composer.clone();
            let first = matched == 0;
            let insert = format!("/{} ", cmd.name.trim_start_matches('/'));
            matched += 1;
            scroll = scroll.child(
                h_flex()
                    .id(SharedString::from(format!("slash-acp-{slot_tag}-{idx}")))
                    .h(px(32.0))
                    .px(px(10.0))
                    .gap(px(10.0))
                    .items_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(first, |d| d.bg(palette.fill_soft))
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, win, cx| {
                        comp.update(cx, |c, cx| c.set_draft(&insert, win, cx));
                    })
                    .child(
                        div()
                            .min_w(px(90.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(format!("/{}", cmd.name.trim_start_matches('/'))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(cmd.description.clone()),
                    ),
            );
        }
    }

    let mut builtin_added = false;
    for (idx, (cmd, desc, icon, action)) in SLASH_COMMANDS.iter().enumerate() {
        if !needle.is_empty() && !cmd.starts_with(&needle) && !desc.to_lowercase().contains(trimmed)
        {
            continue;
        }
        if !builtin_added {
            scroll = scroll.child(section_head("Commands", palette));
            builtin_added = true;
        }
        let comp = composer.clone();
        let first = matched == 0;
        let act = *action;
        matched += 1;
        scroll = scroll.child(
            h_flex()
                .id(SharedString::from(format!("slash-{slot_tag}-{idx}")))
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(first, |d| d.bg(palette.fill_soft))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    comp.update(cx, |c, cx| c.apply_slash(act, win, cx));
                })
                .child(
                    Icon::new(icon.clone())
                        .size(px(14.0))
                        .text_color(palette.text_secondary),
                )
                .child(
                    div()
                        .w(px(76.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(*cmd),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(*desc),
                ),
        );
    }

    if matched == 0 {
        scroll = scroll.child(empty_hint("No matching slash commands.", palette));
    }
    popover_shell(palette)
        .w_full()
        .child(scroll)
        .into_any_element()
}

pub(super) fn render_mention_popover(
    query: &str,
    files: &[WorkspaceEntry],
    loading: bool,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let needle = query.trim().to_lowercase();
    let hover = palette.row_hover;
    let mut box_el = popover_shell(palette)
        .w(px(380.0))
        .max_w_full()
        .child(section_head("Mention a file", palette));

    if loading && files.is_empty() {
        return box_el
            .child(empty_hint("Loading workspace files…", palette))
            .into_any_element();
    }

    let mut count = 0usize;
    for entry in files {
        let rel = &entry.resource.relative_path;
        if !needle.is_empty() && !rel.to_lowercase().contains(&needle) {
            continue;
        }
        let dir = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let comp = composer.clone();
        let path = rel.clone();
        let first = count == 0;
        count += 1;
        box_el = box_el.child(
            h_flex()
                .id(SharedString::from(format!("mention-{slot_tag}-{count}")))
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(9.0))
                .cursor_pointer()
                .when(first, |d| d.bg(palette.fill_soft))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    comp.update(cx, |c, cx| c.insert_mention(&path, win, cx));
                })
                .child(
                    Icon::new(IconName::File)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_primary)
                        .child(entry.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(dir),
                ),
        );
        if count >= 8 {
            break;
        }
    }

    if count == 0 {
        box_el = box_el.child(empty_hint("No matching workspace files.", palette));
    }
    box_el.into_any_element()
}

fn empty_hint(text: &'static str, palette: &SagePalette) -> impl IntoElement {
    div()
        .px(px(10.0))
        .py(px(8.0))
        .text_xs()
        .text_color(palette.text_muted)
        .child(text)
}

pub(super) fn spawn_mention_walk(
    state: &Entity<WorkbenchState>,
    mention_project_id: &mut Option<String>,
    mention_loading: &mut bool,
    mention_files: &mut Vec<WorkspaceEntry>,
    cx: &mut Context<ComposerView>,
) -> Option<Task<()>> {
    let (pid, rt) = {
        let s = state.read(cx);
        (
            s.active_project.as_ref().map(|p| p.id.clone()),
            s.runtime.clone(),
        )
    };
    let pid = pid?;
    let same_project = mention_project_id.as_deref() == Some(pid.as_str());
    if same_project && (*mention_loading || !mention_files.is_empty()) {
        return None;
    }
    if !same_project {
        mention_files.clear();
    }
    *mention_project_id = Some(pid.clone());
    *mention_loading = true;
    let req_pid = pid.clone();
    Some(cx.spawn(async move |this, cx| {
        let res = cx
            .background_executor()
            .spawn(async move { rt.list_workspace_files_bounded(&pid) })
            .await;
        let _ = this.update(cx, |v, cx| {
            v.finish_mention_walk(&req_pid, res.ok().map(|(e, _)| e), cx);
        });
    }))
}
