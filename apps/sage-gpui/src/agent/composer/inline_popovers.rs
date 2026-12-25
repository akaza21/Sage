//! Inline composer popovers triggered from the textarea:
//! - Icon-equipped `/` slash-command popover backed by real live/cached harness commands + Sage built-ins
//! - `@` file mention popover backed by bounded workspace walks.

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, v_flex};
use sage_acp_core::NativeControl;
use sage_core::error::AppResult;

#[path = "slash_format.rs"]
mod slash_format;

use self::slash_format::{format_slash_display_title, slash_semantic_icon, slash_shows_chevron};
use super::ComposerView;
use super::dispatch::extract_mention_query;
use super::location_menus::render_mention_no_project_row;
use super::popovers::{ActivePopoverCtx, empty_hint, picker_row, section_head};
use super::target::slot_project;
use crate::agent::ChatSlot;
use crate::popover::popover_surface;
use crate::runtime::SlashCommandEntry;
use crate::state::WorkbenchState;
use crate::state::composer::mention_path;
use crate::theme::SagePalette;
use crate::ui::picks;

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
/// exact raw/title -> prefix raw/title -> substring raw/title -> description substring.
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
            let title = format_slash_display_title(&entry.name).to_lowercase();
            let tier = if name == trimmed || title == trimmed {
                0
            } else if name.starts_with(&trimmed) || title.starts_with(&trimmed) {
                1
            } else if name.contains(&trimmed) || title.contains(&trimmed) {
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

pub(super) fn filtered_mention_files<'a>(query: &str, files: &'a [String]) -> Vec<&'a str> {
    let needle = query.trim().to_lowercase();
    files
        .iter()
        .map(String::as_str)
        .filter(|path| needle.is_empty() || path.to_lowercase().contains(&needle))
        .take(8)
        .collect()
}

pub(super) fn render_slash_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = ctx.slot_tag;
    let mut scroll = v_flex()
        .id(SharedString::from(format!("slash-scroll-{slot_tag}")))
        .track_scroll(ctx.slash_scroll)
        .max_h(px(300.0))
        .pr(px(10.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let entries = ranked_slash_entries(ctx.draft, ctx.slash_commands);
    let selected = ctx.inline_selected_idx.min(entries.len().saturating_sub(1));
    let is_filtered = !ctx.draft.trim().trim_start_matches('/').is_empty();
    let mut heading = None;
    for (idx, entry) in entries.iter().enumerate() {
        let title = match (is_filtered, entry.is_sage_builtin) {
            (true, _) => "Matching commands",
            (false, true) => "Sage",
            (false, false) => "Commands",
        };
        if heading.replace(title) != Some(title) {
            scroll = scroll.child(section_head(title, palette));
        }
        let id = format!("slash-{slot_tag}-{idx}");
        let row = render_slash_row(id, entry, idx == selected, palette, composer);
        scroll = scroll.child(row);
    }
    if entries.is_empty() {
        scroll = scroll.child(empty_hint("No matching slash commands.", palette));
    }
    popover_surface(palette)
        .w_full()
        .overflow_hidden()
        .child(scroll)
        .into_any_element()
}

fn render_slash_row(
    id: String,
    entry: &SlashCommandEntry,
    active: bool,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let picked = entry.clone();
    let display_title = format_slash_display_title(&entry.name);
    let icon = slash_semantic_icon(&entry.name, &entry.description);
    let arg_hint = entry
        .hint
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_owned);
    let is_submenu_ctrl = matches!(
        entry.native_control,
        Some(
            NativeControl::ModelPicker
                | NativeControl::EffortPicker
                | NativeControl::AccessMenu
                | NativeControl::UsagePanel
                | NativeControl::McpPanel
        )
    );
    let show_chevron = arg_hint.is_none() && slash_shows_chevron(&entry.name, is_submenu_ctrl);

    picker_row(id, palette)
        .h(px(34.0))
        .when(active, |d| d.bg(palette.row_selected))
        .on_click(picks(composer, move |c, window, cx| {
            c.activate_slash_entry(&picked, window, cx);
        }))
        .child(Icon::new(icon).size(px(15.0)).text_color(if active {
            palette.text_secondary
        } else {
            palette.text_muted
        }))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .child(display_title),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(entry.description.clone()),
        )
        .when_some(arg_hint, |r, hint| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child(hint),
            )
        })
        .when(show_chevron, |r| {
            r.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(12.0))
                    .text_color(palette.text_dim),
            )
        })
}

pub(super) fn render_mention_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = ctx.slot_tag;
    let list = popover_surface(palette)
        .w(px(380.0))
        .max_w_full()
        .child(section_head("Mention a file", palette));
    if ctx.is_projectless {
        let choose = render_mention_no_project_row(slot_tag, palette, composer);
        return list.child(choose).into_any_element();
    }
    if ctx.mention_loading && ctx.mention_files.is_empty() {
        let rows =
            crate::loading::render_list_skeleton("mention-files-skeleton", 3, *palette, true);
        return list
            .child(div().px(px(8.0)).py(px(6.0)).child(rows))
            .into_any_element();
    }

    let query = extract_mention_query(ctx.draft).unwrap_or("");
    let matches = filtered_mention_files(query, ctx.mention_files);
    if matches.is_empty() {
        let none = empty_hint("No matching workspace files.", palette);
        return list.child(none).into_any_element();
    }
    let selected = ctx.inline_selected_idx.min(matches.len() - 1);
    let rows = matches.into_iter().enumerate().map(|(idx, path)| {
        let (dir, name) = path.rsplit_once(['/', ':']).unwrap_or(("", path));
        let path = path.to_owned();
        picker_row(format!("mention-{slot_tag}-{idx}"), palette)
            .h(px(32.0))
            .when(idx == selected, |row| row.bg(palette.fill_soft))
            .on_click(picks(composer, move |c, window, cx| {
                c.insert_mention_at_cursor(&path, window, cx);
            }))
            .child(
                Icon::new(IconName::File)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_primary)
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .child(dir.to_owned()),
            )
    });
    list.children(rows).into_any_element()
}

pub(super) fn spawn_mention_walk(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    mention_project_id: &mut Option<String>,
    mention_walked_project_id: &mut Option<String>,
    mention_loading: &mut bool,
    mention_files: &mut Vec<String>,
    cx: &mut Context<ComposerView>,
) -> Option<Task<()>> {
    let (pid, rt) = {
        let s = state.read(cx);
        let pid = slot_project(s, slot).map(|project| project.id);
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
        let paths: AppResult<_> = cx
            .background_executor()
            .spawn(async move {
                let project = rt.project_summary(&pid)?;
                let (files, _) = rt.list_workspace_files_bounded(&pid)?;
                let paths = files
                    .iter()
                    .map(|file| mention_path(Some(&project), &file.resource));
                Ok(paths.collect())
            })
            .await;
        let _ = this.update(cx, |v, cx| {
            v.finish_mention_walk(&req_pid, paths.ok(), cx);
        });
    }))
}
