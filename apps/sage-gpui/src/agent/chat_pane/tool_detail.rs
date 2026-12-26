//! What the rows of tool calls share, and the Input and Output that open below them.

use gpui::{AnyElement, Div, FontWeight, Hsla, SharedString, Stateful, div, prelude::*, px};
use gpui_component::{Icon, h_flex, v_flex};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemProjection, ToolPresentation};

use super::display_prefs::{default_tool_expanded, is_tool_live};
use super::folds::{flip_from_default, folds, is_open};
use super::turn_items::TurnRenderCtx;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::fold_icon;

/// The trimmed text, if there is any.
pub(super) fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

pub(super) struct ToolRow<'a> {
    pub ctx: &'a TurnRenderCtx<'a>,
    pub palette: &'a SagePalette,
    pub item: &'a ItemProjection,
    pub input: Option<&'a str>,
    pub output: Option<&'a str>,
    pub is_open: bool,
    opens: bool,
}

impl<'a> ToolRow<'a> {
    pub(super) fn new(
        item: &'a ItemProjection,
        presentation: &ToolPresentation,
        [input, output]: [Option<&'a str>; 2],
        ctx: &'a TurnRenderCtx<'a>,
    ) -> Self {
        let opens = default_tool_expanded(presentation, ctx.transcript_display);
        let row = Self {
            ctx,
            palette: ctx.palette,
            item,
            input,
            output,
            is_open: false,
            opens,
        };
        let is_open = is_open(&ctx.pane_ref.shell_overrides, &row.id("sh"), opens);
        Self { is_open, ..row }
    }

    pub(super) fn id(&self, kind: &str) -> String {
        let slot_tag = self.ctx.pane_ref.slot.tag();
        format!("{kind}-{slot_tag}-{}", self.item.id.as_str())
    }

    pub(super) fn is_live(&self) -> bool {
        is_tool_live(self.item.tool_state)
    }

    pub(super) fn has_failed(&self) -> bool {
        self.item.tool_state == Some(ToolState::Failed)
    }

    pub(super) fn state_color(&self, done: Hsla, otherwise: Hsla) -> Hsla {
        match self.item.tool_state {
            Some(ToolState::Failed) => self.palette.danger.opacity(0.75),
            Some(ToolState::InProgress | ToolState::Pending) => self.palette.accent,
            Some(ToolState::WaitingForApproval) => self.palette.warning,
            Some(ToolState::Completed) => done,
            _ => otherwise,
        }
    }

    /// The color of a part that does not stand out while the tool waits for approval.
    pub(super) fn quiet_color(&self, done: Hsla) -> Hsla {
        let muted = self.palette.text_muted;
        match self.item.tool_state {
            Some(ToolState::WaitingForApproval) => muted,
            _ => self.state_color(done, muted),
        }
    }

    pub(super) fn text_color(&self) -> Hsla {
        if self.is_live() {
            self.palette.text_muted
        } else {
            self.palette.text_secondary
        }
    }

    /// `text` in `color`, with light moving over it while the tool runs.
    pub(super) fn moving_text(&self, text: &str, color: Hsla) -> Div {
        self.ctx.moving_text(text, self.is_live(), color)
    }

    pub(super) fn line(&self, kind: &str, icon: Icon) -> Stateful<Div> {
        h_flex()
            .id(SharedString::from(self.id(kind)))
            .min_h(px(24.0))
            .px(px(6.0))
            .gap(px(7.0))
            .rounded(px(6.0))
            .child(icon)
    }

    pub(super) fn chevron(&self) -> Icon {
        let icon = fold_icon(self.is_open).size(px(11.0));
        icon.text_color(self.palette.text_dim)
    }

    /// Opens and closes the Input and Output when `part` is clicked.
    pub(super) fn opens_io(&self, part: Stateful<Div>) -> Stateful<Div> {
        let opens = self.opens;
        let key = self.id("sh");
        folds(part, key, self.ctx.pane, self.palette, move |pane, key| {
            flip_from_default(&mut pane.shell_overrides, key, opens);
        })
    }

    /// `line`, which opens its Input and Output below itself if it has one.
    pub(super) fn with_io(&self, line: Stateful<Div>, input: Option<&str>) -> AnyElement {
        let output = filled(self.output);
        if input.is_none() && output.is_none() {
            return line.into_any_element();
        }
        let line = self.opens_io(line).child(self.chevron());
        let drawer = self.is_open.then(|| self.drawer(input, output));
        v_flex()
            .gap(px(3.0))
            .child(line)
            .children(drawer)
            .into_any_element()
    }

    pub(super) fn drawer(&self, input: Option<&str>, output: Option<&str>) -> Div {
        render_tool_io_drawer(input, output, self.has_failed(), self.palette)
    }
}

fn concise_path_display(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    let cleaned = trimmed
        .strip_prefix("file:///")
        .or_else(|| trimmed.strip_prefix("file://"))
        .unwrap_or(trimmed);
    let normalized = cleaned.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    let short = if parts.len() > 3 && (normalized.starts_with('/') || normalized.contains(':')) {
        format!("…/{}", parts[parts.len() - 3..].join("/"))
    } else {
        normalized
    };
    if short.chars().count() > 100 {
        let clipped: String = short.chars().take(99).collect();
        format!("{clipped}…")
    } else {
        short
    }
}

fn extract_path_from_input(input: &str) -> Option<String> {
    const PATH_KEYS: &[&str] = &[
        "path",
        "file_path",
        "filepath",
        "absolute_path",
        "absolutepath",
        "target_file",
        "targetfile",
        "file",
        "uri",
        "directory",
        "directorypath",
    ];
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        for (k, v) in &map {
            let kl = k.to_ascii_lowercase();
            if PATH_KEYS.contains(&kl.as_str())
                && let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
            {
                return Some(concise_path_display(s));
            }
        }
    }
    for segment in trimmed.split([',', '\n']) {
        let seg = segment.trim();
        for sep in ['=', ':'] {
            if let Some((k, v)) = seg.split_once(sep) {
                let kl = k.trim().trim_matches('"').to_ascii_lowercase();
                if PATH_KEYS.contains(&kl.as_str()) {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        return Some(concise_path_display(val));
                    }
                }
            }
        }
    }
    let first = trimmed.lines().next()?.trim();
    if !first.is_empty() && !first.starts_with('{') && !first.starts_with('[') {
        return Some(concise_path_display(first));
    }
    None
}

/// Extracts the best concise file target path from `resources` (including `Unavailable` entries)
/// or, when absent, from `input_summary`.
pub fn extract_file_target_hint(
    resources: &[SafeResourceLocation],
    input_summary: Option<&str>,
) -> Option<String> {
    for loc in resources {
        match loc {
            SafeResourceLocation::Resource { resource } => {
                let p = resource.relative_path.as_str().trim();
                if !p.is_empty() {
                    return Some(p.to_owned());
                }
            }
            SafeResourceLocation::Unavailable {
                display_resource: Some(r),
                ..
            } => {
                let p = r.relative_path.as_str().trim();
                if !p.is_empty() {
                    return Some(p.to_owned());
                }
            }
            SafeResourceLocation::Unavailable { label, .. } => {
                let l = label.as_str().trim();
                if l.contains(['/', '\\']) {
                    return Some(concise_path_display(l));
                }
            }
        }
    }
    input_summary.and_then(extract_path_from_input)
}

fn is_generic_file_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "" | "read"
            | "read file"
            | "read_file"
            | "reading"
            | "reading file"
            | "view file"
            | "view_file"
            | "edit"
            | "edit file"
            | "edit_file"
            | "write"
            | "write file"
            | "write_file"
            | "delete"
            | "delete file"
            | "move"
            | "move file"
    )
}

/// Formats a file tool display line (`Read`, `Edit`, `Delete`, `Move`, `ImageView`) so generic
/// labels like `"Read file"` always include the concise target path when available.
pub fn format_file_tool_display(
    label: &str,
    verb: &str,
    resources: &[SafeResourceLocation],
    input_summary: Option<&str>,
) -> String {
    if let Some(path) = extract_file_target_hint(resources, None) {
        return format!("{verb} {path}");
    }
    let trimmed = label.trim();
    if is_generic_file_label(trimmed) {
        if let Some(path) = extract_file_target_hint(&[], input_summary) {
            return format!("{verb} {path}");
        }
        return if trimmed.is_empty() {
            verb.to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    let rest = match trimmed.split_once(' ') {
        Some((first, rest)) if is_file_verb(first) => rest,
        _ => trimmed,
    };
    format!("{verb} {rest}")
}

fn is_file_verb(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "read"
            | "reading"
            | "edit"
            | "edited"
            | "editing"
            | "write"
            | "wrote"
            | "writing"
            | "create"
            | "created"
            | "creating"
            | "delete"
            | "deleted"
            | "deleting"
            | "move"
            | "moved"
            | "moving"
            | "view"
            | "viewed"
            | "viewing"
            | "list"
    )
}

const MAX_TOOL_DETAIL_CHARS: usize = 1200;

fn bound_detail_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_TOOL_DETAIL_CHARS {
        let mut clipped: String = trimmed.chars().take(MAX_TOOL_DETAIL_CHARS).collect();
        clipped.push_str("\n…");
        clipped
    } else {
        trimmed.to_owned()
    }
}

/// Renders an expandable Linear-styled Input / Output detail drawer beneath a tool row.
pub(super) fn render_tool_io_drawer(
    input: Option<&str>,
    output: Option<&str>,
    failed: bool,
    palette: &SagePalette,
) -> Div {
    let section = |title: &'static str, title_color: Hsla, text: &str, text_color: Hsla| {
        v_flex()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    .child(title),
            )
            .child(
                div()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5))
                    .line_height(px(17.0))
                    .whitespace_normal()
                    .text_color(text_color)
                    .child(bound_detail_text(text)),
            )
    };
    let (dim, secondary) = (palette.text_dim, palette.text_secondary);
    let (border, output_title, title_color, output_color) = if failed {
        let danger = palette.danger;
        (
            danger.opacity(0.25),
            "Error",
            danger.opacity(0.78),
            secondary,
        )
    } else {
        (palette.hairline, "Output", dim, palette.text_muted)
    };
    v_flex()
        .ml(px(14.0))
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(border)
        .children(filled(input).map(|input| section("Input", dim, input, secondary)))
        .children(filled(output).map(|text| section(output_title, title_color, text, output_color)))
}
