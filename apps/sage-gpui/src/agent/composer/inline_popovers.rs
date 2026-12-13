//! Inline composer popovers triggered from the textarea:
//! - Icon-equipped `/` slash-command popover backed by real live/cached harness commands + Sage built-ins
//! - `@` file mention popover backed by bounded workspace walks.

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::WorkspaceEntry;

use super::ComposerView;
use super::popovers::{popover_shell, section_head};
use crate::runtime::SlashCommandEntry;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlashAction {
    New,
    ClearDraft,
    Plan,
    Changes,
    Overview,
    Files,
    Usage,
    Editor,
    Settings,
}

pub(super) fn parse_sage_builtin_slash(raw: &str) -> Option<SlashAction> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "/new" => Some(SlashAction::New),
        "/clear-draft" => Some(SlashAction::ClearDraft),
        "/plan" => Some(SlashAction::Plan),
        "/changes" => Some(SlashAction::Changes),
        "/overview" => Some(SlashAction::Overview),
        "/files" => Some(SlashAction::Files),
        "/usage" => Some(SlashAction::Usage),
        "/editor" => Some(SlashAction::Editor),
        "/settings" => Some(SlashAction::Settings),
        _ => None,
    }
}

/// Filters and ranks slash commands across both harness & Sage built-in entries:
/// exact name -> name prefix -> name substring -> description substring.
/// When the query is empty, preserves grouped order (harness commands first, then Sage built-ins).
pub fn ranked_slash_entries<'a>(
    query: &str,
    commands: &'a [SlashCommandEntry],
) -> Vec<&'a SlashCommandEntry> {
    let trimmed = query.trim().trim_start_matches('/').to_lowercase();
    if trimmed.is_empty() {
        let mut harness_cmds: Vec<&SlashCommandEntry> = commands
            .iter()
            .filter(|e| !e.is_sage_builtin)
            .take(32)
            .collect();
        let sage_cmds: Vec<&SlashCommandEntry> =
            commands.iter().filter(|e| e.is_sage_builtin).collect();
        harness_cmds.extend(sage_cmds);
        return harness_cmds;
    }
    let mut scored: Vec<(u8, usize, &SlashCommandEntry)> = commands
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            let name = entry.name.trim_start_matches('/').to_lowercase();
            let tier = if name == trimmed {
                0
            } else if name.starts_with(&trimmed) {
                1
            } else if name.contains(&trimmed) {
                2
            } else if entry.description.to_lowercase().contains(&trimmed) {
                3
            } else {
                return None;
            };
            Some((tier, idx, entry))
        })
        .collect();
    scored.sort_by_key(|(tier, idx, _)| (*tier, *idx));
    scored.into_iter().take(40).map(|(_, _, e)| e).collect()
}

pub(super) fn filtered_mention_files<'a>(
    query: &str,
    files: &'a [WorkspaceEntry],
) -> Vec<&'a WorkspaceEntry> {
    let needle = query.trim().to_lowercase();
    files
        .iter()
        .filter(|e| needle.is_empty() || e.resource.relative_path.to_lowercase().contains(&needle))
        .take(8)
        .collect()
}

fn slash_entry_icon(entry: &SlashCommandEntry) -> AssetIcon {
    match entry.name.trim_start_matches('/') {
        "new" => AssetIcon::SquarePen,
        "clear" | "clear-draft" => AssetIcon::RotateCw,
        "goal" | "plan" => AssetIcon::ListChecks,
        "review" | "changes" | "diff" => AssetIcon::FileDiff,
        "overview" | "status" => AssetIcon::Layers,
        "files" | "search" => AssetIcon::Eye,
        "editor" => AssetIcon::FileText,
        "access" | "permissions" => AssetIcon::Shield,
        "settings" | "model" | "config" => AssetIcon::Settings,
        "compact" | "context" | "effort" => AssetIcon::Sparkles,
        "mcp" | "tools" => AssetIcon::Wrench,
        _ => match entry.source_label.as_deref() {
            Some("Skill") => AssetIcon::Sparkles,
            Some("MCP") | Some("Plugin") | Some("Extension") => AssetIcon::Wrench,
            Some("Prompt") => AssetIcon::FileText,
            _ if entry.is_action => AssetIcon::Terminal,
            _ => AssetIcon::Slash,
        },
    }
}

pub(super) fn render_slash_popover(
    query: &str,
    commands: &[SlashCommandEntry],
    selected_idx: usize,
    scroll_handle: &ScrollHandle,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let mut scroll = v_flex()
        .id(SharedString::from(format!("slash-scroll-{slot_tag}")))
        .track_scroll(scroll_handle)
        .max_h(px(280.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let trimmed_q = query.trim().trim_start_matches('/');
    let entries = ranked_slash_entries(query, commands);
    let total = entries.len();
    let clamped_sel = if total > 0 {
        selected_idx.min(total - 1)
    } else {
        0
    };

    if trimmed_q.is_empty() {
        let harness_cmds: Vec<_> = entries
            .iter()
            .copied()
            .filter(|e| !e.is_sage_builtin)
            .collect();
        let sage_cmds: Vec<_> = entries
            .iter()
            .copied()
            .filter(|e| e.is_sage_builtin)
            .collect();
        let mut matched = 0usize;
        if !harness_cmds.is_empty() {
            scroll = scroll.child(section_head("Harness commands & skills", palette));
            for (idx, entry) in harness_cmds.into_iter().enumerate() {
                let active = matched == clamped_sel;
                matched += 1;
                scroll = scroll.child(render_slash_row(
                    format!("slash-h-{slot_tag}-{idx}"),
                    entry,
                    active,
                    hover,
                    palette,
                    composer,
                ));
            }
        }
        if !sage_cmds.is_empty() {
            scroll = scroll.child(section_head("Sage commands", palette));
            for (idx, entry) in sage_cmds.into_iter().enumerate() {
                let active = matched == clamped_sel;
                matched += 1;
                scroll = scroll.child(render_slash_row(
                    format!("slash-s-{slot_tag}-{idx}"),
                    entry,
                    active,
                    hover,
                    palette,
                    composer,
                ));
            }
        }
        if matched == 0 {
            scroll = scroll.child(empty_hint("No matching slash commands.", palette));
        }
    } else if entries.is_empty() {
        scroll = scroll.child(empty_hint("No matching slash commands.", palette));
    } else {
        scroll = scroll.child(section_head("Matching commands", palette));
        for (idx, entry) in entries.into_iter().enumerate() {
            scroll = scroll.child(render_slash_row(
                format!("slash-r-{slot_tag}-{idx}"),
                entry,
                idx == clamped_sel,
                hover,
                palette,
                composer,
            ));
        }
    }
    popover_shell(palette)
        .w_full()
        .child(scroll)
        .into_any_element()
}

fn render_slash_row(
    id: String,
    entry: &SlashCommandEntry,
    active: bool,
    hover: gpui::Hsla,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let comp = composer.clone();
    let entry_clone = entry.clone();
    let cmd_name = entry.name.trim_start_matches('/').to_owned();
    let is_sage = entry.is_sage_builtin;
    let icon = slash_entry_icon(entry);

    h_flex()
        .id(SharedString::from(id))
        .h(px(32.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .when(active, |d| d.bg(palette.fill_soft))
        .hover(move |s| s.bg(hover))
        .on_click(move |_, win, cx| {
            let picked = entry_clone.clone();
            comp.update(cx, |c, cx| c.activate_slash_entry(&picked, win, cx));
        })
        .child(Icon::new(icon).size(px(14.0)).text_color(if is_sage {
            palette.accent_text
        } else {
            palette.text_secondary
        }))
        .child(
            div()
                .flex_shrink_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .child(format!("/{cmd_name}")),
        )
        .when_some(
            entry.hint.clone().filter(|h| !h.trim().is_empty()),
            |r, h| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(h),
                )
            },
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(entry.description.clone()),
        )
        .when_some(entry.source_label.clone(), |r, src| {
            r.child(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(palette.row_hover)
                    .text_size(px(10.0))
                    .text_color(palette.text_dim)
                    .child(src),
            )
        })
}

pub(super) fn render_mention_popover(
    query: &str,
    files: &[WorkspaceEntry],
    loading: bool,
    selected_idx: usize,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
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

    let matches = filtered_mention_files(query, files);
    let clamped_sel = if !matches.is_empty() {
        selected_idx.min(matches.len() - 1)
    } else {
        0
    };

    for (idx, entry) in matches.iter().enumerate() {
        let rel = &entry.resource.relative_path;
        let dir = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let comp = composer.clone();
        let path = rel.clone();
        let active = idx == clamped_sel;
        box_el = box_el.child(
            h_flex()
                .id(SharedString::from(format!("mention-{slot_tag}-{idx}")))
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(9.0))
                .cursor_pointer()
                .when(active, |d| d.bg(palette.fill_soft))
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
    }

    if matches.is_empty() {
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
    mention_walked_project_id: &mut Option<String>,
    mention_loading: &mut bool,
    mention_files: &mut Vec<WorkspaceEntry>,
    cx: &mut Context<ComposerView>,
) -> Option<Task<()>> {
    let (pid, rt) = {
        let s = state.read(cx);
        let pid = (!s.is_active_project_private())
            .then(|| s.active_project.as_ref().map(|p| p.id.clone()))
            .flatten();
        (pid, s.runtime.clone())
    };
    let pid = pid?;
    let same_project = mention_project_id.as_deref() == Some(pid.as_str());
    let already_walked = mention_walked_project_id.as_deref() == Some(pid.as_str());
    if same_project && (*mention_loading || already_walked || !mention_files.is_empty()) {
        return None;
    }
    if !same_project {
        mention_files.clear();
        *mention_walked_project_id = None;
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
