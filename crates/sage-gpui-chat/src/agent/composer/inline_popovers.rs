//! Inline composer popovers triggered from the textarea:
//! - Icon-equipped `/` slash-command popover backed by real live/cached harness commands + Sage built-ins
//! - `@` file mention popover backed by bounded workspace walks.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, StyledExt as _, v_flex};
use sage_acp_core::NativeControl;

#[path = "slash_format.rs"]
mod slash_format;

use self::slash_format::{format_slash_display_title, slash_semantic_icon, slash_shows_chevron};
use super::ComposerView;
use super::location_menus::render_mention_no_project_row;
use super::popovers::{ActivePopoverCtx, empty_hint, picker_row, section_head};
use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::runtime::SlashCommandEntry;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{picks, tinted_icon, words};

sage_core::text_enum! {
    pub(super) enum SlashAction {
        New => "/new",
        ClearDraft => "/clear-draft",
        Plan => "/plan",
        Changes => "/changes",
        Overview => "/overview",
        Files => "/files",
        Usage => "/usage",
        Editor => "/editor",
        Settings => "/settings",
    }
}

pub(super) fn parse_sage_builtin_slash(raw: &str) -> Option<SlashAction> {
    SlashAction::parse(&raw.trim().to_ascii_lowercase())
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
        let harness = commands.iter().filter(|e| !e.is_sage_builtin).take(32);
        let sage = commands.iter().filter(|e| e.is_sage_builtin);
        return harness.chain(sage).collect();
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

pub(super) fn extract_mention_at_cursor(
    text: &str,
    cursor_byte: usize,
) -> Option<(usize, usize, &str)> {
    let mut cursor = cursor_byte.min(text.len());
    while cursor > 0 && !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let before = &text[..cursor];
    let start = before
        .rfind(char::is_whitespace)
        .map(|idx| idx + before[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let prefix = &text[start..cursor];
    let query = prefix.strip_prefix('@')?;
    let after = &text[cursor..];
    let end = cursor + after.find(char::is_whitespace).unwrap_or(after.len());
    Some((start, end, query))
}

fn extract_mention_query(text: &str) -> Option<&str> {
    extract_mention_at_cursor(text, text.len()).map(|(_, _, query)| query)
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
        .track_scroll(&ctx.view.slash_scroll)
        .max_h(px(300.0))
        .pr(px(10.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let entries = ranked_slash_entries(ctx.draft, &ctx.view.cached_slash_commands);
    let selected = ctx
        .view
        .inline_selected_idx
        .min(entries.len().saturating_sub(1));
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

    let icon_color = if active {
        palette.text_secondary
    } else {
        palette.text_muted
    };

    picker_row(id, palette)
        .h(px(34.0))
        .when(active, |d| d.bg(palette.row_selected))
        .on_click(picks(composer, move |c, window, cx| {
            c.activate_slash_entry(&picked, window, cx);
        }))
        .child(tinted_icon(icon, 15.0, icon_color))
        .child(
            words(13.0, palette.text_primary, display_title)
                .flex_shrink_0()
                .font_medium(),
        )
        .child(
            words(12.5, palette.text_muted, entry.description.clone())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .children(arg_hint.map(|hint| {
            words(11.5, palette.text_dim, hint)
                .flex_shrink_0()
                .max_w(relative(0.25))
                .truncate()
        }))
        .when(show_chevron, |row| {
            row.child(tinted_icon(IconName::ChevronRight, 12.0, palette.text_dim))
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
    if ctx.project.is_none() {
        let choose = render_mention_no_project_row(slot_tag, palette, composer);
        return list.child(choose).into_any_element();
    }
    if ctx.view.mention_loading && ctx.view.mention_files.is_empty() {
        let rows = sage_gpui_core::loading::render_list_skeleton(
            "mention-files-skeleton",
            3,
            *palette,
            true,
        );
        return list
            .child(div().px(px(8.0)).py(px(6.0)).child(rows))
            .into_any_element();
    }

    let query = extract_mention_query(ctx.draft).unwrap_or("");
    let matches = filtered_mention_files(query, &ctx.view.mention_files);
    if matches.is_empty() {
        let none = empty_hint("No matching workspace files.", palette);
        return list.child(none).into_any_element();
    }
    let selected = ctx.view.inline_selected_idx.min(matches.len() - 1);
    let rows = matches.into_iter().enumerate().map(|(idx, path)| {
        let (dir, name) = path.rsplit_once(['/', ':']).unwrap_or(("", path));
        let icon = render_file_icon(path, 13.0, palette);
        let path = path.to_owned();
        picker_row(format!("mention-{slot_tag}-{idx}"), palette)
            .h(px(32.0))
            .when(idx == selected, |row| row.bg(palette.fill_soft))
            .on_click(picks(composer, move |c, window, cx| {
                c.insert_mention_at_cursor(&path, window, cx);
            }))
            .child(icon)
            .child(words(12.5, palette.text_primary, name.to_owned()))
            .child(
                words(11.5, palette.text_muted, dir.to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
    });
    list.children(rows).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::extract_mention_at_cursor;
    use crate::agent::composer::queued::replace_mention_at_cursor;

    #[test]
    fn a_picked_file_replaces_only_the_mention_at_the_cursor() {
        let text = "fix @src/ma please";
        assert_eq!(extract_mention_at_cursor(text, 11), Some((4, 11, "src/ma")));
        assert_eq!(extract_mention_at_cursor(text, 18), None);
        assert_eq!(extract_mention_at_cursor("mail a@b.com now", 12), None);
        let (replaced, caret) = replace_mention_at_cursor(text, 11, "src/main.rs");
        assert_eq!(replaced, "fix @src/main.rs please");
        assert_eq!(caret, "fix @src/main.rs ".len());
    }
}
