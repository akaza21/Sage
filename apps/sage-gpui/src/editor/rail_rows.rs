//! Row renderers for the Explorer and Source Control (Git) rail panels.

use gpui::{AnyElement, Context, Entity, FontWeight, Hsla, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::WorkspaceEntry;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::rail::EditorRail;
use super::rail_git::{GitOp, discard_key};

pub(super) struct TreeRow {
    pub(super) entry: WorkspaceEntry,
    pub(super) depth: usize,
    pub(super) expanded: bool,
}

pub(super) fn notice_text(text: String, color: Hsla) -> AnyElement {
    div()
        .p_3()
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

pub(super) fn render_no_folder_empty_state(
    state: Entity<WorkbenchState>,
    palette: SagePalette,
) -> AnyElement {
    v_flex()
        .p_3()
        .gap_2p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child("No Folder Opened"),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child("You have not yet opened a folder."),
        )
        .child(
            h_flex()
                .id("rail-explorer-open-folder")
                .h(px(28.0))
                .w_full()
                .px_3()
                .gap_1p5()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(palette.accent)
                .text_color(palette.text_inverse)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(move |s| s.opacity(0.9))
                .on_click(move |_, _, cx| {
                    prompt_open_project_folder(state.clone(), cx);
                })
                .child(
                    Icon::new(AssetIcon::FolderPlus)
                        .size(px(13.0))
                        .text_color(palette.text_inverse),
                )
                .child("Open Folder"),
        )
        .into_any_element()
}

pub(super) fn render_tree_row(
    idx: usize,
    row: TreeRow,
    active_res: Option<&ResourceRef>,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let is_dir = row.entry.kind == "directory";
    let is_active = !is_dir && active_res == Some(&row.entry.resource);
    let icon = match (is_dir, row.expanded) {
        (true, true) => IconName::FolderOpen,
        (true, false) => IconName::Folder,
        (false, _) => IconName::FileText,
    };
    let resource = row.entry.resource.clone();
    let color = if row.entry.ignored {
        palette.text_dim
    } else if is_active {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let chevron = if row.expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let icon_color = if is_dir {
        palette.accent_text
    } else {
        palette.text_muted
    };
    h_flex()
        .id(("explorer-row", idx))
        .h(px(26.0))
        .mx(px(4.0))
        .pl(px(6.0 + (row.depth as f32) * 14.0))
        .pr_2()
        .gap_1p5()
        .rounded(px(6.0))
        .cursor_pointer()
        .when(is_active, |this| this.bg(palette.row_selected))
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            if is_dir {
                this.explorer.toggle_dir(
                    &this.state,
                    resource.root_id.clone(),
                    resource.relative_path.clone(),
                    cx,
                );
            } else {
                let r = resource.clone();
                this.state.update(cx, |st, cx| st.open_file_tab(r, cx));
            }
        }))
        .when(is_dir, |this| {
            this.child(Icon::new(chevron).xsmall().text_color(palette.text_muted))
        })
        .child(Icon::new(icon).xsmall().text_color(icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(color)
                .truncate()
                .child(row.entry.name),
        )
        .into_any_element()
}

pub(super) fn render_git_row(
    idx: usize,
    change: FileChange,
    active_res: Option<&ResourceRef>,
    confirm_discard: Option<&str>,
    busy: bool,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let is_active = active_res == Some(&change.resource);
    let key = discard_key(&change.resource);
    let confirming = confirm_discard == Some(key.as_str());
    let badge = git_badge(&change);
    let name = change
        .resource
        .relative_path
        .rsplit('/')
        .next()
        .unwrap_or(&change.resource.relative_path)
        .to_owned();
    let (r_open, r_stage, r_unstage, r_discard) = (
        change.resource.clone(),
        change.resource.clone(),
        change.resource.clone(),
        change.resource,
    );
    let label_el = h_flex()
        .id(("git-open", idx))
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            let r = r_open.clone();
            this.state.update(cx, |st, cx| st.open_diff_tab(r, cx));
        }))
        .child(
            div()
                .w(px(14.0))
                .text_xs()
                .text_color(git_badge_color(badge, palette))
                .flex_shrink_0()
                .child(badge),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(palette.text_primary)
                .truncate()
                .child(name),
        );

    if confirming {
        return v_flex()
            .mx(px(4.0))
            .px_2()
            .py_1()
            .gap_1()
            .rounded(px(6.0))
            .bg(palette.danger_surface)
            .border_1()
            .border_color(palette.danger)
            .child(h_flex().w_full().child(label_el))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_1()
                    .child(div().text_xs().text_color(palette.danger).child("Discard?"))
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                Button::new(("git-discard-confirm", idx))
                                    .xsmall()
                                    .danger()
                                    .disabled(busy)
                                    .label("Confirm")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git.confirm_discard_file(
                                            &this.state,
                                            r_discard.clone(),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(("git-discard-cancel", idx))
                                    .xsmall()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.cancel_discard(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element();
    }

    h_flex()
        .mx(px(4.0))
        .px_2()
        .py_1()
        .gap_1()
        .rounded(px(6.0))
        .when(is_active, |this| this.bg(palette.row_selected))
        .hover(move |s| s.bg(palette.row_hover))
        .child(label_el)
        .child(git_action_btn(idx, r_stage, GitOp::Stage, busy, cx))
        .child(git_action_btn(idx, r_unstage, GitOp::Unstage, busy, cx))
        .child(git_discard_btn(idx, key, busy, cx))
        .into_any_element()
}

fn git_action_btn(
    idx: usize,
    resource: ResourceRef,
    op: GitOp,
    busy: bool,
    cx: &mut Context<EditorRail>,
) -> Button {
    let (tag, icon, tip) = op.meta();
    Button::new((tag, idx))
        .xsmall()
        .ghost()
        .compact()
        .disabled(busy)
        .icon(icon)
        .tooltip(tip)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.git.git_mutate(&this.state, resource.clone(), op, cx);
        }))
}

fn git_discard_btn(idx: usize, key: String, busy: bool, cx: &mut Context<EditorRail>) -> Button {
    let (tag, icon, tip) = GitOp::Discard.meta();
    Button::new((tag, idx))
        .xsmall()
        .ghost()
        .compact()
        .disabled(busy)
        .icon(icon)
        .tooltip(tip)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.git.request_discard(key.clone(), cx);
        }))
}

fn git_badge(change: &FileChange) -> &'static str {
    if change.worktree_status == "untracked" {
        return "?";
    }
    for s in [
        change.index_status.as_str(),
        change.worktree_status.as_str(),
    ] {
        match s {
            "conflicted" => return "!",
            "added" => return "A",
            "deleted" => return "D",
            "renamed" => return "R",
            "modified" | "typeChanged" => return "M",
            _ => {}
        }
    }
    "M"
}

fn git_badge_color(badge: &str, palette: SagePalette) -> Hsla {
    match badge {
        "A" | "?" => palette.success,
        "D" | "!" => palette.danger,
        _ => palette.warning,
    }
}
